// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos that are in OneDrive but not on this computer: finds out which there are, and fetches
//! their previews, and the whole file of one that's opened. What's deleted
//! goes to OneDrive's recycle bin, and what's written over stays there as an earlier version. Nothing goes online while "Stay offline" is on.
//!
//! The rest of Photos keeps asking for a photo by the path it would have here; what isn't there is
//! looked for with `far`. An account on a Nextcloud server is asked by `nextcloud`, which answers in
//! the same words.

pub mod nextcloud;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
const PREVIEWS: u64 = 4 << 30;
const FILES: u64 = 4 << 30;

/// How often what changed online is asked for, while Photos is open.
const AGAIN: Duration = Duration::from_secs(5 * 60);

const FIELDS: &str = "id,name,size,parentReference,file,folder,deleted,root,remoteItem,photo,image,video,location,fileSystemInfo";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- signing in ----

fn token(account: &str, fresh: bool) -> Result<Token, No> {
    static TOKENS: Mutex<Option<HashMap<String, Token>>> = Mutex::new(None);
    // (a test's made-up server)
    if cfg!(test) && account.starts_with("http://127.0.0.1:") {
        return Ok(Token {
            access: "made up".into(),
            expires: Instant::now() + Duration::from_secs(9),
            graph: account.into(),
        });
    }
    let mut all = lock(&TOKENS);
    let all = all.get_or_insert_default();
    if let Some(t) = all.get(account)
        && !fresh
        && t.expires > Instant::now()
    {
        return Ok(t.clone());
    }
    // (DriveDeck may have signed out of one that was signed in to here too)
    let at = crate::storage::onedrive::sign_in_of(account).unwrap_or_else(|| account.into());
    let t = graph::token(&at).map_err(|words| No {
        // (0 is only no network, which is waited for: signing in again isn't)
        status: match words == graph::not_reached() {
            true => 0,
            false => 401,
        },
        wait: None,
        words,
    });
    // (one that Microsoft doesn't take any more is told of in Options)
    let mut refused = lock(&REFUSED);
    match &t {
        Err(e) if e.status == 401 && !refused.iter().any(|a| a == account) => {
            refused.push(account.into());
        }
        Ok(_) => refused.retain(|a| a != account),
        _ => {}
    }
    drop(refused);
    let t = t?;
    all.insert(account.into(), t.clone());
    if let Err(e) = crate::storage::onedrive::renew(&at) {
        crate::note!("online: the sign-in stays the one it was: {e}");
    }
    Ok(t)
}

static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Does this account have to be signed in to again?
pub fn refused(account: &str) -> bool {
    nextcloud::refused(account) || lock(&REFUSED).iter().any(|a| a == account)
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

/// Not now, while it does.
fn left_alone() -> Result<(), No> {
    match quiet() {
        Duration::ZERO => Ok(()),
        left => Err(No {
            status: 429,
            wait: Some(left),
            words: String::new(),
        }),
    }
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
        return Some(News::Other(id));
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
                    // (what's written when a camera has no date; there are older photos than 1970)
                    .filter(|t| chrono::Datelike::year(t) > 1800 && t.timestamp() != 0)
                    .map(|t| match video {
                        // (a video's is in UTC: as the clock here had it, like those of files)
                        true => t.with_timezone(&chrono::Local).naive_local(),
                        false => t.naive_utc(),
                    }),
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
        // (previews that are looked at go first; but it does go on)
        let from = Instant::now();
        while previews_wait() && from.elapsed() < Duration::from_secs(8) && !stale(round) {
            std::thread::sleep(Duration::from_millis(100));
        }
        if stale(round) {
            return Err(stopped());
        }
        match ask(account, &mut |t| cloud::json(t, url)) {
            // (the network went away: half a list isn't thrown away for that. For half an hour)
            Err(e) if e.status == 0 && crate::settings::online() && tries < 180 => {
                tries += 1;
                let from = Instant::now();
                while from.elapsed() < Duration::from_secs(10) && !stale(round) {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            Err(e) if (e.status == 429 || e.status >= 500) && tries < 6 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500 << tries.min(4)));
            }
            r => return r,
        }
    }
}

/// The photos of the camera roll (else those right in Pictures), while the whole list is still being
/// read: most people look at those first. With the folders they're in.
fn first_ones(account: &str, base: &str, round: u64, found: &Mutex<Vec<News>>) {
    let special = |name: &str| part(account, &format!("{base}/special/{name}"), round).ok();
    let Some(pictures) = special("photos") else {
        return;
    };
    let roll = special("cameraroll");
    let id = roll.as_ref().unwrap_or(&pictures)["id"].as_str();
    let mut url = id.map(|id| {
        format!(
            "{base}/items/{}/children?$top=1000&$select={FIELDS}",
            cloud::part(id)
        )
    });
    lock(found).extend(news(&pictures));
    lock(found).extend(roll.as_ref().and_then(news));
    while let Some(u) = url {
        let Ok(v) = part(account, &u, round) else {
            return;
        };
        lock(found).extend(read_news(&v).filter(|n| matches!(n, News::Is(_))));
        url = v["@odata.nextLink"].as_str().map(String::from);
    }
}

fn read_news(v: &Value) -> impl Iterator<Item = News> {
    v["value"].as_array().into_iter().flatten().filter_map(news)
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
    if crate::storage::onedrive::sign_in_of(&a.id).is_none() {
        return Ok(());
    }
    if crate::storage::only_online(&a.root) {
        let _ = std::fs::create_dir_all(&a.root);
    }
    let base = cloud::drive(
        &token(&a.id, false).map_err(|e| e.words)?,
        drive_id(&a.id).as_deref(),
    );
    // (at most once more from the start)
    for again in [true, false] {
        let from = lib.cloud_from(&a.id).map_err(no)?;
        let (mut url, top) = match from {
            Some(f) => f,
            None => {
                let v =
                    part(&a.id, &format!("{base}/root?$select=id"), round).map_err(|e| e.words)?;
                let top = v["id"].as_str().ok_or(tr!("OneDrive didn't answer."))?;
                lib.forget_cloud(&a.id).map_err(no)?;
                let url = format!("{base}/root/delta?$top=1000&$select={FIELDS}");
                lib.set_cloud_from(&a.id, &url, top, false).map_err(no)?;
                (url, top.to_string())
            }
        };
        // (it's one that's here under another name: only one of them is shown from now on)
        if crate::storage::onedrive::note_drive(&a.id, Some(&top)) {
            TWICE.store(true, Ordering::Release);
        }
        let done = lib.cloud_done(&a.id).map_err(no)?;
        let early = Mutex::new(Vec::new());
        let end = std::thread::scope(|s| {
            if !done {
                s.spawn(|| first_ones(&a.id, &base, round, &early));
            }
            let (mut shown, mut wait) = (Instant::now(), Duration::ZERO);
            loop {
                let v = match part(&a.id, &url, round) {
                    Ok(v) => v,
                    // (too long ago: it's all read again)
                    Err(e) if matches!(e.status, 400 | 404 | 410) && again => return Ok(None),
                    Err(e) => return Err(e.words),
                };
                let first = std::mem::take(&mut *lock(&early));
                lib.cloud_news(&a.id, &first).map_err(no)?;
                let found: Vec<News> = read_news(&v).collect();
                lib.cloud_news(&a.id, &found).map_err(no)?;
                // (kept part by part: stopped now, it goes on from here the next time)
                let on = v["@odata.nextLink"].as_str();
                let next = on.or(v["@odata.deltaLink"].as_str());
                let next = next.ok_or(tr!("OneDrive didn't answer."))?;
                lib.set_cloud_from(&a.id, next, &top, on.is_none())
                    .map_err(no)?;
                match on {
                    Some(u) => url = u.to_string(),
                    None => return join(lib, &top, true).map(Some),
                }
                // (what's found shows meanwhile, less often the longer it takes)
                if shown.elapsed() >= wait {
                    join(lib, &top, false)?;
                    shown = Instant::now();
                    wait = (wait + Duration::from_secs(4)).min(Duration::from_secs(20));
                }
            }
        })?;
        if end.is_some() {
            return Ok(());
        }
        lib.forget_cloud(&a.id).map_err(no)?;
    }
    Ok(())
}

/// What Photos looks at now, and where the library is.
type Places = (Vec<(String, PathBuf)>, Option<PathBuf>);
static PLACES: Mutex<Places> = Mutex::new((Vec::new(), None));

/// A first look goes on.
static LISTING: AtomicU64 = AtomicU64::new(0);

/// Counted up when the next look is due now.
static SOONER: AtomicU64 = AtomicU64::new(0);

/// Looks again right away: much may have changed there.
pub fn look_again() {
    SOONER.fetch_add(1, Ordering::AcqRel);
}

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
    let changed: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(changed);
    // (a server that's slow, or isn't on, holds nothing else up)
    let (own, microsoft): (Vec<Source>, Vec<Source>) =
        accounts.into_iter().partition(|a| nextcloud::is(&a.id));
    let groups = std::iter::once(microsoft).chain(own.into_iter().map(|a| vec![a]));
    for (n, some) in groups.enumerate() {
        let (library, changed) = (library.to_path_buf(), changed.clone());
        std::thread::spawn(move || keep_looking(&library, &some, round, n == 0, &*changed));
    }
}

/// Looks at these accounts, one after the other, again and again. `tidies`: and at what's kept here.
fn keep_looking(
    library: &Path,
    accounts: &[Source],
    round: u64,
    tidies: bool,
    changed: &(dyn Fn() + Sync),
) {
    // (one look at a time: the one before may still be putting its things away)
    static LOOKING: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let me = accounts.first().map_or("", |a| a.id.as_str());
    let me = if nextcloud::is(me) { me } else { "" };
    loop {
        let mut all = lock(&LOOKING);
        if !all.iter().any(|a| a == me) {
            all.push(me.to_string());
            break;
        }
        drop(all);
        if stale(round) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    struct Done<'a>(&'a str);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            lock(&LOOKING).retain(|a| a != self.0);
        }
    }
    let _done = Done(me);
    let mut tidied: Option<Instant> = None;
    while !stale(round) {
        // (it looks at everything that's kept: not each time round)
        if tidies && tidied.is_none_or(|t| t.elapsed() >= AGAIN) {
            tidy();
            tidied = Some(Instant::now());
        }
        let (sooner, hearts) = (
            SOONER.load(Ordering::Acquire),
            HEARTS.load(Ordering::Acquire),
        );
        // (looked again soon, should it be let online)
        let mut again = Duration::from_secs(5);
        if crate::settings::online()
            && let Ok(lib) = Library::open(library)
        {
            again = AGAIN;
            for a in accounts {
                let first = !lib.cloud_done(&a.id).unwrap_or(true);
                LISTING.fetch_add(u64::from(first), Ordering::AcqRel);
                let done = if nextcloud::is(&a.id) {
                    nextcloud::look(&lib, a, round, changed)
                } else {
                    look(&lib, a, round, changed)
                };
                LISTING.fetch_sub(u64::from(first), Ordering::AcqRel);
                if first {
                    changed();
                }
                let done = done.and_then(|()| {
                    if !nextcloud::is(&a.id) || stale(round) {
                        return Ok(());
                    }
                    if nextcloud::hearts(&lib, &a.id, round)? {
                        changed();
                    }
                    // (there can be thousands: a new look, or a heart, doesn't wait for them)
                    let waits = || {
                        SOONER.load(Ordering::Acquire) != sooner
                            || HEARTS.load(Ordering::Acquire) != hearts
                    };
                    if nextcloud::ask_undated(&lib, a, round, &waits, changed)? {
                        again = Duration::ZERO;
                    }
                    Ok(())
                });
                if let Err(e) = done
                    && !stale(round)
                {
                    crate::note!("online: {e}");
                    again = Duration::from_secs(60);
                }
            }
        }
        let from = Instant::now();
        while from.elapsed() < again && !stale(round) && SOONER.load(Ordering::Acquire) == sooner {
            std::thread::sleep(Duration::from_millis(500));
            // (one was given or taken away here: the server hears it soon, once for many)
            let now = HEARTS.load(Ordering::Acquire);
            if nextcloud::is(me) && now != hearts {
                std::thread::sleep(Duration::from_secs(2));
                if HEARTS.load(Ordering::Acquire) == now {
                    break;
                }
            }
        }
    }
}

/// It became known which drive an account is: two of them may be the same one.
static TWICE: AtomicBool = AtomicBool::new(false);

/// Are the accounts to be looked through again, as two may be one? (Said once.)
pub fn may_be_twice() -> bool {
    TWICE.swap(false, Ordering::AcqRel)
}

/// Counted up when favourites changed here.
static HEARTS: AtomicU64 = AtomicU64::new(0);

/// Favourites were given or taken away: where they're kept too hears of it soon.
pub fn hearts_changed() {
    HEARTS.fetch_add(1, Ordering::AcqRel);
}

// ---- one photo ----

/// The library, for a quick look from any thread: opened once in each and kept.
fn quick<T>(f: impl FnOnce(&Library) -> rusqlite::Result<T>) -> Option<T> {
    thread_local!(static LIB: std::cell::RefCell<Option<(PathBuf, Library)>> =
        const { std::cell::RefCell::new(None) });
    let library = lock(&PLACES).1.clone()?;
    LIB.with_borrow_mut(|l| {
        if l.as_ref().is_none_or(|(p, _)| *p != library) {
            *l = Library::open(&library).ok().map(|lib| (library, lib));
        }
        f(&l.as_ref()?.1).ok()
    })
}

/// The photo that would have this path here, when it's only online.
pub fn far(path: &Path) -> Option<Far> {
    let (account, rel) = place(path)?;
    quick(|l| l.far(&account, &rel)).flatten()
}

/// What the service has at this path, also when it's on this computer: for files that are there and only
/// online all the same, as the services' own programs keep them on Windows.
pub fn listed(path: &Path) -> Option<Far> {
    let (account, rel) = place(path)?;
    quick(|l| l.listed(&account, &rel)).flatten()
}

/// The account whose folder it's in, and what it's called there.
fn place(path: &Path) -> Option<(String, String)> {
    let places = lock(&PLACES);
    // (an account inside another's folder: the inner one's)
    let (a, root) = places
        .0
        .iter()
        .filter(|(_, root)| path.starts_with(root))
        .max_by_key(|(_, root)| root.components().count())?;
    let rel = path.strip_prefix(root).ok()?;
    rel.to_str()?;
    let rel = crate::storage::key(rel);
    Some((a.clone(), rel))
}

fn cache() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("ddp-online-{}", std::process::id()));
    }
    drivedeck_core::core::cache_home().join("drivedeck-photos/online")
}

fn folder(f: &Far, what: &str) -> std::io::Result<PathBuf> {
    let dir = cache()
        .join(what)
        .join(format!("{:x}", md5::compute(&f.account)));
    drivedeck_core::core::create_private_dir(&dir)?;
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
    let _ = crate::storage::files::set_date(p, SystemTime::now());
}

fn preview_file(f: &Far) -> Result<PathBuf, No> {
    let dir = folder(f, "previews").map_err(unkept)?;
    Ok(dir.join(format!("{}.jpg", mark(f))))
}

/// (Whole or not at all.)
fn keep(file: &Path, got: &[u8]) -> Result<(), No> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let new = file.with_extension(format!("{}.new", NUMBER.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&new, got)
        .and_then(|()| std::fs::rename(&new, file))
        .inspect_err(|_| drop(std::fs::remove_file(&new)))
        .map_err(unkept)
}

/// As big as a preview is let be.
const PREVIEW: u64 = 16 << 20;

/// Its preview, 800 pixels at most: kept from before, or fetched now.
pub fn preview(f: &Far) -> Result<PathBuf, No> {
    if nextcloud::is(&f.account) {
        return nextcloud::preview(f);
    }
    let file = preview_file(f)?;
    if file.exists() {
        used(&file);
        return Ok(file);
    }
    left_alone()?;
    let got = ask(&f.account, &mut |t| {
        let url = format!("{}/thumbnails/0/large/content", item(t, f));
        cloud::bytes(t, &url, PREVIEW)
    })?;
    keep(&file, &got)?;
    Ok(file)
}

/// How big a picture is asked for where a preview is too small, to read what's written in it.
pub const BIG: u32 = 1600;

/// What a search looks at of a photo that's only online: its preview, or a picture `big` pixels
/// long, which isn't kept. None: OneDrive has none of it.
pub fn glimpse(f: &Far, big: Option<u32>) -> Result<Option<image::DynamicImage>, No> {
    // (it's in no hurry: a few at a time, however many searches there are)
    static AT_ONCE: Mutex<usize> = Mutex::new(0);
    static FREE: Condvar = Condvar::new();
    const FEW: usize = 3;
    struct Place;
    impl Drop for Place {
        fn drop(&mut self) {
            *lock(&AT_ONCE) -= 1;
            FREE.notify_one();
        }
    }
    let mut now = lock(&AT_ONCE);
    while *now >= FEW {
        now = FREE.wait(now).unwrap_or_else(|e| e.into_inner());
    }
    *now += 1;
    drop(now);
    let _place = Place;
    let got = match big {
        Some(big) if nextcloud::is(&f.account) => nextcloud::bigger(f, big),
        None => preview(f).and_then(|p| std::fs::read(p).map_err(unkept)),
        Some(big) => left_alone().and_then(|()| {
            ask(&f.account, &mut |t| {
                let url = format!("{}/thumbnails/0/c{big}x{big}/content", item(t, f));
                cloud::bytes(t, &url, PREVIEW)
            })
        }),
    };
    match got {
        Ok(b) => Ok(image::load_from_memory(&b).ok()),
        Err(e) if matches!(e.status, 400 | 404 | 406) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What OneDrive says the content of these adds up to, as it is now (`sum_of`). One that it doesn't
/// tell of, or that isn't as it was, isn't in it.
pub fn sums(them: &[Far]) -> HashMap<String, String> {
    let mut accounts: HashMap<&str, Vec<&Far>> = HashMap::new();
    // (a Nextcloud server tells of none that could be compared)
    for f in them.iter().filter(|f| !nextcloud::is(&f.account)) {
        accounts.entry(&f.account).or_default().push(f);
    }
    let mut out = HashMap::new();
    for (account, them) in accounts {
        for some in them.chunks(20) {
            let got = left_alone().and_then(|()| {
                ask(account, &mut |t| {
                    let url = |f: &&Far| format!("{}?$select=id,size,file", item(t, f));
                    cloud::batch(t, &some.iter().map(url).collect::<Vec<_>>())
                })
            });
            // (no connection, or it's asked too much: without them, nothing is claimed)
            let Ok(got) = got else { break };
            for (f, (status, v)) in some.iter().zip(got) {
                let sum = v["file"]["hashes"]["quickXorHash"].as_str();
                if let (200, Some(sum), true) = (status, sum, v["size"] == f.size) {
                    out.insert(f.id.clone(), sum.to_string());
                }
            }
        }
    }
    out
}

/// Is something on screen still waited for, or does Microsoft want to be left alone?
pub fn busy() -> bool {
    !quiet().is_zero() || previews_wait() || nextcloud::previews_wait()
}

/// Only if it was fetched already.
pub fn preview_kept(f: &Far) -> Option<PathBuf> {
    preview_file(f).ok().filter(|p| p.is_file())
}

// ---- many previews ----
// Microsoft takes a second or two for each, however small, and refuses everything for a while when
// it's asked too much at once. So one question finds out where up to 200 neighbours in a folder
// are; many are fetched at the same time, but only as many as it puts up with; and what's looked
// at goes before everything else.

/// What's wanted: a number for whoever asked, or None for one that's only likely to be, soon.
type Wanted = (Option<i64>, Far);

struct Previews {
    now: Vec<(i64, Far)>,
    soon: VecDeque<Far>,
    /// Where they are.
    found: Vec<(Wanted, String)>,
    found_soon: VecDeque<(Wanted, String)>,
    /// So many are being fetched, and may be; not before then.
    busy: usize,
    most: f32,
    rest: Instant,
}

static WANTED: Mutex<Option<Previews>> = Mutex::new(None);
static MORE: Condvar = Condvar::new();

/// No more than this wait: what was scrolled past long ago is asked for again if it's back.
const MOST: usize = 400;

/// So many are fetched at the same time at best, and at worst.
const FETCHERS: f32 = 24.0;
const FEW: f32 = 3.0;

fn wanted<T>(f: impl FnOnce(&mut Previews) -> T) -> T {
    f(lock(&WANTED).get_or_insert_with(|| Previews {
        now: Vec::new(),
        soon: VecDeque::new(),
        found: Vec::new(),
        found_soon: VecDeque::new(),
        busy: 0,
        most: 12.0,
        rest: Instant::now(),
    }))
}

/// Are previews that are looked at still on their way?
fn previews_wait() -> bool {
    wanted(|w| !w.now.is_empty() || !w.found.is_empty())
}

/// Who hears of previews: that one is there, or that it isn't and may be tried again after a while.
#[derive(Clone, Copy)]
pub struct Told {
    pub ready: fn(i64, &Path),
    pub later: fn(i64, Duration),
}

static TOLD: std::sync::OnceLock<Told> = std::sync::OnceLock::new();

/// Fetches the preview of one that's looked at now; the last asked for comes first.
pub fn want(id: i64, f: Far) {
    let dropped: Vec<(i64, Far)> = if nextcloud::is(&f.account) {
        nextcloud::want(id, f)
    } else {
        let over = wanted(|w| {
            w.now.push((id, f));
            let over = w.now.len().saturating_sub(MOST);
            w.now.drain(..over).collect()
        });
        MORE.notify_all();
        over
    };
    if let Some(t) = TOLD.get() {
        dropped
            .iter()
            .for_each(|d| (t.later)(d.0, Duration::from_millis(500)));
    }
}

/// These are likely to be looked at next, in this order; others that waited so are forgotten.
pub fn soon(these: Vec<PathBuf>) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let me = LAST.fetch_add(1, Ordering::AcqRel) + 1;
    let last = move || LAST.load(Ordering::Acquire) == me;
    std::thread::spawn(move || {
        // (just opened: where the accounts are isn't known yet)
        let from = Instant::now();
        while lock(&PLACES).1.is_none() {
            if !last() || from.elapsed() > Duration::from_secs(60) {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let these = these.iter().filter_map(|p| far(p));
        let (own, these): (VecDeque<Far>, VecDeque<Far>) =
            these.partition(|f| nextcloud::is(&f.account));
        if last() {
            nextcloud::soon(own);
        }
        wanted(|w| {
            if last() {
                w.soon = these;
                w.found_soon.clear();
            }
        });
        MORE.notify_all();
    });
}

/// Starts the threads that fetch previews. Once.
pub fn fetch_previews(told: Told) {
    if TOLD.set(told).is_err() {
        return;
    }
    nextcloud::fetch_previews(told);
    for _ in 0..2 {
        std::thread::spawn(|| {
            loop {
                find();
            }
        });
    }
    for _ in 0..FETCHERS as usize {
        std::thread::spawn(|| {
            loop {
                fetch();
            }
        });
    }
}

/// Waits till there's something to take. (`then`: there is, but not just yet.)
fn wait_for<T>(take: impl Fn(&mut Previews) -> Option<T>, then: impl Fn(&Previews) -> bool) -> T {
    wanted(|_| ());
    let mut w = lock(&WANTED);
    loop {
        let p = w.as_mut().expect("made above");
        if let Some(t) = take(p) {
            return t;
        }
        w = if then(p) {
            let short = Duration::from_millis(100);
            let r = MORE.wait_timeout(w, short);
            r.unwrap_or_else(|e| e.into_inner()).0
        } else {
            MORE.wait(w).unwrap_or_else(|e| e.into_inner())
        };
    }
}

/// What's asked for in one go, all of one account.
const TOGETHER: usize = 100;

fn some_of(w: &mut Previews) -> Option<Vec<Wanted>> {
    let mut out = Vec::new();
    if let Some((_, f)) = w.now.last() {
        let account = f.account.clone();
        while out.len() < TOGETHER
            && let Some((id, f)) = w.now.pop_if(|n| n.1.account == account)
        {
            out.push((Some(id), f));
        }
    } else if w.found.is_empty() && w.found_soon.len() < 20 {
        let account = w.soon.front()?.account.clone();
        while out.len() < TOGETHER
            && w.soon.front().is_some_and(|f| f.account == account)
            && let Some(f) = w.soon.pop_front()
        {
            out.push((None, f));
        }
    }
    (!out.is_empty()).then_some(out)
}

fn ready(id: Option<i64>, file: &Path) {
    if let (Some(id), Some(t)) = (id, TOLD.get()) {
        (t.ready)(id, file);
    }
}

fn later(id: Option<i64>, e: &No) {
    // (OneDrive has no preview of it: it stays a plain tile)
    let never = matches!(e.status, 400 | 403 | 404 | 406);
    if let (Some(id), Some(t), false) = (id, TOLD.get(), never) {
        (t.later)(id, e.wait.unwrap_or(Duration::from_secs(15)));
    }
}

/// Where previews are, as Microsoft said not long ago. (Such an address works for about an hour.)
type Addresses = HashMap<(String, String), (String, Instant)>;
static ADDRESSES: Mutex<Option<Addresses>> = Mutex::new(None);
const GOOD: Duration = Duration::from_secs(20 * 60);

fn address_of(f: &Far) -> Option<String> {
    let all = lock(&ADDRESSES);
    let (url, when) = all.as_ref()?.get(&(f.account.clone(), f.id.clone()))?;
    (when.elapsed() < GOOD).then(|| url.clone())
}

fn learn(account: &str, them: impl Iterator<Item = (String, String)>) {
    let mut all = lock(&ADDRESSES);
    let all = all.get_or_insert_default();
    if all.len() > 5000 {
        all.retain(|_, a| a.1.elapsed() < GOOD);
    }
    let now = Instant::now();
    all.extend(them.map(|(id, url)| ((account.to_string(), id), (url, now))));
}

/// Stretches of a folder's names, at most 200 long, that hold many of the wanted ones: from which
/// name to which.
fn stretches(names: &[String], wanted: &std::collections::HashSet<&str>) -> Vec<(String, String)> {
    let at: Vec<usize> = (0..names.len())
        .filter(|n| wanted.contains(names[*n].as_str()))
        .collect();
    let (mut out, mut k) = (Vec::new(), 0);
    while k < at.len() {
        let end = at.partition_point(|p| *p < at[k] + 200);
        // (fewer are found quicker one by one)
        if end - k >= 8 {
            out.push((names[at[k]].clone(), names[at[end - 1]].clone()));
            k = end;
        } else {
            k += 1;
        }
    }
    out
}

/// Asks where all previews in a stretch of a folder are.
fn ask_stretch(account: &str, parent: &str, from: &str, to: &str) -> Result<(), No> {
    let name = |n: &str| cloud::part(&format!("'{}'", n.replace('\'', "''")));
    let v = ask(account, &mut |t| {
        let url = format!(
            "{}/items/{}/children?$top=200&$select=id&$expand=thumbnails($select=large)&$filter=name%20ge%20{}%20and%20name%20le%20{}",
            cloud::drive(t, drive_id(account).as_deref()),
            cloud::part(parent),
            name(from),
            name(to)
        );
        cloud::json(t, &url)
    })?;
    let all = v["value"].as_array().into_iter().flatten();
    learn(
        account,
        all.filter_map(|i| {
            let url = i["thumbnails"][0]["large"]["url"].as_str()?;
            Some((i["id"].as_str()?.to_string(), url.to_string()))
        }),
    );
    Ok(())
}

/// Sends those whose address is known on to be fetched; the others are left.
fn send(these: Vec<Wanted>) -> Vec<Wanted> {
    let mut left = Vec::new();
    wanted(|w| {
        for one in these {
            match address_of(&one.1) {
                Some(url) if one.0.is_some() => w.found.push((one, url)),
                Some(url) => w.found_soon.push_back((one, url)),
                None => left.push(one),
            }
        }
    });
    MORE.notify_all();
    left
}

/// Finds out where some previews are.
fn find() {
    // (they're asked for one after the other: a moment, so that they go together)
    let calm = |w: &Previews| quiet().is_zero() && (!w.now.is_empty() || !w.soon.is_empty());
    let asks = |w: &Previews| !w.now.is_empty() || !w.soon.is_empty();
    wait_for(|w| calm(w).then_some(()), asks);
    std::thread::sleep(Duration::from_millis(40));
    let some = wait_for(|w| calm(w).then(|| some_of(w)).flatten(), asks);
    let mut far = Vec::new();
    // (the last asked for came first, and is to be fetched first: found's last)
    for (id, f) in some.into_iter().rev() {
        match preview_file(&f) {
            Ok(file) if file.exists() => {
                if id.is_some() {
                    used(&file);
                    ready(id, &file);
                }
            }
            Ok(_) => far.push((id, f)),
            Err(e) => later(id, &e),
        }
    }
    let mut far = send(far);
    let Some(account) = far.first().map(|f| f.1.account.clone()) else {
        return;
    };
    // whole stretches of folders first
    let mut folders: HashMap<String, Vec<String>> = HashMap::new();
    for (_, f) in &far {
        if let Some((parent, name)) = quick(|l| l.cloud_at(&account, &f.id)).flatten() {
            folders.entry(parent).or_default().push(name);
        }
    }
    let mut problem = None;
    for (parent, names) in folders.iter().filter(|f| f.1.len() >= 8) {
        let all = quick(|l| l.cloud_names(&account, parent)).unwrap_or_default();
        let these = names.iter().map(String::as_str).collect();
        for (from, to) in stretches(&all, &these) {
            match ask_stretch(&account, parent, &from, &to) {
                Ok(()) => far = send(far),
                // (it can't be asked that way there: one by one, then)
                Err(e) if matches!(e.status, 400 | 404 | 501) => {}
                Err(e) => problem = Some(e),
            }
        }
    }
    // the others by themselves, 20 to a question
    for some in far.chunks(20) {
        if problem.is_some() || !quiet().is_zero() {
            break;
        }
        let got = ask(&account, &mut |t| {
            let url = |f: &Wanted| format!("{}/thumbnails/0/large", item(t, &f.1));
            cloud::batch(t, &some.iter().map(url).collect::<Vec<_>>())
        });
        match got {
            Ok(got) => {
                for ((id, f), (status, v)) in some.iter().zip(got) {
                    if let (200, Some(url)) = (status, v["url"].as_str()) {
                        learn(&account, std::iter::once((f.id.clone(), url.to_string())));
                    } else if status == 429 {
                        *lock(&QUIET) = Some(Instant::now() + Duration::from_secs(5));
                    } else {
                        let e = No {
                            status,
                            wait: None,
                            words: String::new(),
                        };
                        later(*id, &e);
                        GONE.with_borrow_mut(|g| g.push(f.id.clone()));
                    }
                }
            }
            Err(e) => problem = Some(e),
        }
    }
    let gone = GONE.take();
    far.retain(|f| !gone.contains(&f.1.id));
    let left = send(far);
    match problem {
        Some(e) if e.status != 429 && e.status != 503 => {
            left.iter().for_each(|(id, _)| later(*id, &e));
            // (not in a rush, should there be no network)
            std::thread::sleep(Duration::from_secs(1));
        }
        // (asked to wait: they stay at the front)
        _ => wanted(|w| {
            let back = left.into_iter().filter_map(|(id, f)| Some((id?, f)));
            w.now.extend(back);
        }),
    }
}

thread_local!(static GONE: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });

/// Fetches one from where it is.
fn fetch() {
    let (one, url) = wait_for(
        |w| {
            if w.busy >= w.most as usize || Instant::now() < w.rest {
                return None;
            }
            // (what's only likely never takes all there is)
            let likely = w.found.is_empty() && w.busy < w.most as usize / 2;
            let next = w.found.pop();
            let next = next.or_else(|| likely.then(|| w.found_soon.pop_front()).flatten())?;
            w.busy += 1;
            Some(next)
        },
        |w| (!w.found.is_empty() || !w.found_soon.is_empty()) && Instant::now() < w.rest,
    );
    let (id, f) = &one;
    let done = if crate::settings::online() {
        preview_file(f).and_then(|file| {
            keep(&file, &cloud::open_bytes(&url, PREVIEW)?)?;
            Ok(file)
        })
    } else {
        Err(offline())
    };
    let status = done.as_ref().err().map(|e| e.status);
    let slow = matches!(status, Some(429 | 503));
    wanted(|w| {
        w.busy -= 1;
        if slow {
            // (it's said to all that are on their way: that's one time, not one for each)
            if Instant::now() >= w.rest {
                w.most = (w.most / 2.0).max(FEW);
                w.rest = Instant::now() + Duration::from_secs(2);
            }
            match one.0 {
                Some(_) => w.found.push((one.clone(), url.clone())),
                None => w.found_soon.clear(),
            }
        } else if status.is_none() {
            w.most = (w.most + 1.0 / w.most).min(FETCHERS);
        }
    });
    MORE.notify_all();
    match done {
        Ok(file) => ready(*id, &file),
        Err(_) if slow => {}
        Err(mut e) => {
            // (an address that ran out: asked for again)
            if matches!(e.status, 400..=499) {
                if let Some(all) = lock(&ADDRESSES).as_mut() {
                    all.remove(&(f.account.clone(), f.id.clone()));
                }
                e.status = 0;
                e.wait = Some(Duration::from_secs(3));
            }
            later(*id, &e);
        }
    }
}

/// Where its whole file is kept once it was fetched.
fn whole(f: &Far) -> std::io::Result<PathBuf> {
    let dir = folder(f, "files")?.join(mark(f));
    drivedeck_core::core::create_private_dir(&dir)?;
    Ok(dir.join(crate::storage::files::local_name(&f.name)))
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
    let mut far = |n: u64| far((n as f32 / size).min(1.0));
    let got = if nextcloud::is(&f.account) {
        nextcloud::save(f, &new, &mut far)
    } else {
        ask(&f.account, &mut |t| {
            let _ = std::fs::remove_file(&new);
            cloud::save(t, &format!("{}/content", item(t, f)), &new, &mut far)
        })
    };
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
    if nextcloud::is(&f.account) {
        return nextcloud::stream(f);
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

/// Asks for a change of one, as patiently as Microsoft wants.
fn patiently<T>(f: &Far, how: &mut dyn FnMut(&Token) -> Result<T, No>) -> Result<T, No> {
    patiently_in(&f.account, how)
}

fn patiently_in<T>(account: &str, how: &mut dyn FnMut(&Token) -> Result<T, No>) -> Result<T, No> {
    let mut tries = 0;
    loop {
        std::thread::sleep(quiet().min(Duration::from_secs(60)));
        match ask(account, how) {
            // (0: nothing was heard. It may have come through; more than a moment without a network
            // isn't waited for)
            Err(e)
                if matches!(e.status, 429 | 502..=504) && tries < 5
                    || e.status == 0 && tries < 2 && crate::settings::online() =>
            {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500 << tries));
            }
            r => return r,
        }
    }
}

/// The picture there is of something in the recycle bin: its preview, or the thumbnail of the file
/// that was at `path` on this computer. (There's no asking OneDrive for one any more.)
pub fn picture_in_bin(f: &Far, path: &Path) -> Option<PathBuf> {
    let file = preview_file(f).ok().filter(|p| p.exists());
    file.or_else(|| crate::engine::thumbs::left_of(path, f.modified))
}

/// Is it still there? (When that can't be asked: as far as is known.)
pub fn is_there(f: &Far) -> bool {
    !matches!(same_there(f), Err(e) if e.status == 404)
}

/// Puts it in the service's own recycle bin. Its preview stays, for the Recycle bin page.
pub fn delete(f: &Far) -> Result<(), No> {
    if nextcloud::is(&f.account) {
        nextcloud::delete(f)?;
    } else {
        let mut tries = 0;
        let done = patiently(f, &mut |t| {
            tries += 1;
            cloud::delete(t, &item(t, f))
        });
        match done {
            // (it went the first time, only the answer didn't come)
            Err(e) if e.status == 404 && tries > 1 => {}
            r => r?,
        }
    }
    if let Ok(d) = folder(f, "files") {
        let _ = std::fs::remove_dir_all(d.join(mark(f)));
    }
    Ok(())
}

/// Can Photos get it back out of there? (Microsoft lets apps do that in personal accounts only.)
pub fn can_restore(account: &str) -> bool {
    nextcloud::is(account)
        || crate::storage::onedrive::kind(account) == "personal" && drive_id(account).is_none()
}

/// Gets it back out of the recycle bin; says what it is now, for `back`.
pub fn call_back(f: &Far) -> Result<Value, No> {
    if nextcloud::is(&f.account) {
        return nextcloud::call_back(f);
    }
    if !can_restore(&f.account) {
        return Err(No {
            status: 400,
            wait: None,
            words: tr!(
                "Microsoft doesn't let apps do that in this account. It's in the recycle bin on the OneDrive website."
            ),
        });
    }
    let mut tries = 0;
    let done = patiently(f, &mut |t| {
        tries += 1;
        cloud::restore(t, &item(t, f))
    });
    match done {
        // (back since the first time, only the answer didn't come)
        Err(e) if tries > 1 && !matches!(e.status, 0 | 401) => {
            patiently(f, &mut |t| cloud::json(t, &item(t, f))).map_err(|_| e)
        }
        r => r,
    }
}

/// Something is as `now` says: into the library with it.
fn note(lib: &Library, account: &str, now: Option<News>) {
    if let Some(n @ News::Is(_)) = now {
        let _ = lib.cloud_news(account, &[n]);
    }
    join(lib, account);
}

/// What the list of an account says now is shown. It goes through all of it: once for many changes.
pub fn join(lib: &Library, account: &str) {
    let from = lib.cloud_from(account).ok().flatten();
    let source = sources::current().into_iter().find(|a| a.id == account);
    if let (Some((_, top)), Some(a)) = (from, source) {
        let _ = lib.join_cloud(&a.id, &top, &a.root, &a.skip, false);
    }
}

/// It's out of the recycle bin: into the library with it.
pub fn back(lib: &Library, f: &Far, path: &str, now: &Value) {
    let like = (f.size as i64, f.modified);
    // (its name was taken: what's yours goes along to the new one, before anyone sees it)
    if let Some(name) = now["name"].as_str() {
        let to = match path.rsplit_once('/') {
            Some((d, _)) => format!("{d}/{name}"),
            None => name.to_string(),
        };
        if to.to_lowercase() != path.to_lowercase() {
            let _ = lib.yours_follow(&f.account, path, &to, like);
        } else {
            let _ = lib.returned(&f.account, path, like);
        }
    }
    // (it was sent there again, from a copy: that's another one to the service)
    if now["id"].as_str().is_some_and(|id| id != f.id) {
        let _ = lib.not_in_cloud_bin(&f.account, &f.id);
    }
    // (it's back, whatever comes of this: the next look at the account finds it too)
    let _ = lib.let_back(&f.account, path);
    note(lib, &f.account, news(now));
}

fn strange() -> No {
    No {
        status: 1,
        wait: None,
        words: tr!("OneDrive didn't answer."),
    }
}

/// The folder "Trips/North" of an account, made when it isn't there; "" is the top one.
pub fn folder_id(account: &str, dir: &str) -> Result<String, No> {
    if nextcloud::is(account) {
        return nextcloud::folder_id(account, dir);
    }
    let base = |t: &Token| cloud::drive(t, drive_id(account).as_deref());
    let parts: Vec<String> = dir
        .split('/')
        .filter(|p| !p.is_empty())
        .map(cloud::part)
        .collect();
    let read = |n: usize| {
        patiently_in(account, &mut |t| {
            let at = match n {
                0 => format!("{}/root", base(t)),
                n => format!("{}/root:/{}:", base(t), parts[..n].join("/")),
            };
            cloud::json(t, &format!("{at}?$select=id,folder"))
        })
    };
    let id = |v: Value| {
        let there = v["folder"].is_object();
        v["id"]
            .as_str()
            .filter(|_| there)
            .map(String::from)
            .ok_or_else(strange)
    };
    // (from the deepest one that's there, down)
    let mut n = parts.len();
    let mut at = loop {
        match read(n) {
            Err(e) if e.status == 404 && n > 0 => n -= 1,
            r => break id(r?)?,
        }
    };
    for name in dir.split('/').filter(|p| !p.is_empty()).skip(n) {
        n += 1;
        let made = patiently_in(account, &mut |t| {
            let url = format!("{}/items/{}/children", base(t), cloud::part(&at));
            let what = serde_json::json!({"name": name, "folder": {},
                "@microsoft.graph.conflictBehavior": "fail"});
            cloud::post(t, &url, what)
        });
        at = match made {
            // (someone else made it just now)
            Err(e) if e.status == 409 => id(read(n)?)?,
            r => id(r?)?,
        };
    }
    Ok(at)
}

/// Gives it another name, another folder, or both. `number`: a name that's taken there gets a
/// number. Says what it is now, for `moved`.
pub fn rename(f: &Far, name: &str, parent: &str, number: bool) -> Result<Value, No> {
    if nextcloud::is(&f.account) {
        return nextcloud::rename(f, name, parent, number);
    }
    for n in 1..100 {
        let name = match n {
            1 => name.to_string(),
            n => crate::storage::files::numbered(name, n),
        };
        let done = patiently(f, &mut |t| {
            let what = serde_json::json!({"name": name, "parentReference": {"id": parent}});
            cloud::patch(t, &item(t, f), what)
        });
        match done {
            Err(e) if e.status == 409 && number => {}
            Err(e) if e.status == 409 => {
                return Err(No {
                    words: tr!("There's already a file with that name in this folder."),
                    ..e
                });
            }
            r => return r,
        }
    }
    Err(strange())
}

/// It has another name or folder now: so it does in the library. Says its path. (`join` afterwards.)
pub fn moved(lib: &Library, f: &Far, from: &str, dir: &str, now: &Value) -> String {
    let name = now["name"].as_str().unwrap_or(&f.name);
    let dir = dir.trim_matches('/');
    let to = match dir {
        "" => name.to_string(),
        d => format!("{d}/{name}"),
    };
    let _ = lib.moved(&f.account, from, &to);
    let _ = lib.let_back(&f.account, &to);
    if let Some(n @ News::Is(_)) = news(now) {
        let _ = lib.cloud_news(&f.account, &[n]);
    }
    to
}

/// What's known of a photo that was changed here before OneDrive has looked at it: what the file
/// says of its picture and its place, and the rest from the one it's made from.
fn like(lib: &Library, f: &Far, bytes: &[u8], now: &Value) -> Option<News> {
    let mut n = news(now)?;
    let was = lib.cloud_one(&f.account, &f.id).ok().flatten();
    if let (News::Is(c), Some(was)) = (&mut n, was.and_then(|c| c.photo))
        && let Some(p) = &mut c.photo
    {
        let size = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok());
        let (orientation, place) = crate::engine::metadata::lies(bytes);
        p.about = Metadata {
            width: size.map(|s| s.0),
            height: size.map(|s| s.1),
            orientation,
            latitude: place.map(|p| p.0),
            longitude: place.map(|p| p.1),
            ..was.about
        };
    }
    Some(n)
}

/// The folders of "Trips/North" as the list would tell of them, for those it hasn't told of yet.
fn new_folders(lib: &Library, account: &str, dir: &str) -> Vec<News> {
    if nextcloud::is(account) {
        return nextcloud::new_folders(lib, account, dir);
    }
    let parts: Vec<String> = dir
        .split('/')
        .filter(|p| !p.is_empty())
        .map(cloud::part)
        .collect();
    let mut found = Vec::new();
    for n in (1..=parts.len()).rev() {
        let now = ask(account, &mut |t| {
            let base = cloud::drive(t, drive_id(account).as_deref());
            let at = parts[..n].join("/");
            cloud::json(t, &format!("{base}/root:/{at}:?$select={FIELDS}"))
        });
        let Some(n @ News::Is(_)) = now.ok().and_then(|v| news(&v)) else {
            break;
        };
        if let News::Is(c) = &n
            && lib.cloud_at(account, &c.id).ok().flatten().is_some()
        {
            break;
        }
        found.push(n);
    }
    found
}

/// A file that's in a folder there: its name, size and time.
pub struct There {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub modified: i64,
    /// What OneDrive makes of its content (`sum_of`).
    pub hash: Option<String>,
}

/// The files of a folder, as they are there now. (What's remembered here may be old, and whoever
/// is told that a photo is there already may delete their own.)
pub fn files_of(account: &str, folder: &str) -> Result<Vec<There>, No> {
    if nextcloud::is(account) {
        return nextcloud::files_of(account, folder);
    }
    let mut out = Vec::new();
    let mut next: Option<String> = None;
    loop {
        let v = patiently_in(account, &mut |t| {
            let base = cloud::drive(t, drive_id(account).as_deref());
            let first = format!(
                "{base}/items/{}/children?$top=1000&$select=id,name,size,file,fileSystemInfo",
                cloud::part(folder)
            );
            cloud::json(t, next.as_deref().unwrap_or(&first))
        })?;
        for f in v["value"].as_array().ok_or_else(strange)? {
            let when = f["fileSystemInfo"]["lastModifiedDateTime"].as_str();
            let when = when.and_then(|w| chrono::DateTime::parse_from_rfc3339(w).ok());
            if let (Some(name), Some(size), Some(when), true) = (
                f["name"].as_str(),
                f["size"].as_u64(),
                when,
                f["file"].is_object(),
            ) {
                out.push(There {
                    id: f["id"].as_str().unwrap_or_default().to_string(),
                    name: name.to_string(),
                    size,
                    modified: when.timestamp(),
                    hash: f["file"]["hashes"]["quickXorHash"]
                        .as_str()
                        .map(String::from),
                });
            }
        }
        next = v["@odata.nextLink"].as_str().map(String::from);
        if next.is_none() {
            return Ok(out);
        }
    }
}

/// Which of them is this file? Also as "name 1.jpg" or "name (2).jpg", which it's called when the name was
/// taken. Its content is compared; where OneDrive doesn't tell that, only one with the very same name
/// and time is it: whoever hears it's there may delete their own.
pub fn already_there<'a>(
    files: &'a [There],
    name: &str,
    file: &Path,
    size: u64,
    modified: i64,
) -> Option<&'a There> {
    let split = |n: &str| {
        let n = n.to_lowercase();
        n.rsplit_once('.')
            .map_or((n.clone(), String::new()), |(a, b)| (a.into(), b.into()))
    };
    let (stem, ext) = split(name);
    let mut mine: Option<Option<String>> = None;
    files.iter().filter(|f| f.size == size).find(|f| {
        let (other, e) = split(&f.name);
        let number = |r: &str| {
            let r = r.strip_prefix(' ').unwrap_or_default();
            let r = r
                .strip_prefix('(')
                .and_then(|r| r.strip_suffix(')'))
                .unwrap_or(r);
            !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit())
        };
        let Some(rest) = other.strip_prefix(&stem).filter(|_| e == ext) else {
            return false;
        };
        if !(rest.is_empty() || number(rest)) {
            return false;
        }
        match &f.hash {
            Some(h) => {
                let mine = mine.get_or_insert_with(|| {
                    let f = std::fs::File::open(file);
                    f.and_then(|mut f| sum_of(&mut f)).ok()
                });
                mine.as_ref() == Some(h)
            }
            None => rest.is_empty() && (f.modified - modified).abs() <= 2,
        }
    })
}

/// OneDrive's own sum of a file's content (quickXorHash): each byte is put in 11 bits further on, round
/// and round in 160 bits, and then how long it is.
pub fn sum_of(from: &mut dyn std::io::Read) -> std::io::Result<String> {
    let (mut sums, mut long, mut piece) = ([0u8; 160], 0u64, vec![0; 160 << 10]);
    loop {
        let n = from.read(&mut piece)?;
        if n == 0 {
            break;
        }
        for (i, b) in piece[..n].iter().enumerate() {
            sums[((long + i as u64) % 160) as usize] ^= b;
        }
        long += n as u64;
    }
    let mut out = [0u8; 20];
    for (i, b) in sums.into_iter().enumerate() {
        let bit = i * 11 % 160;
        let two = u16::from(b) << (bit % 8);
        out[bit / 8] ^= two as u8;
        out[(bit / 8 + 1) % 20] ^= (two >> 8) as u8;
    }
    for (o, l) in out[12..].iter_mut().zip(long.to_le_bytes()) {
        *o ^= l;
    }
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in out.chunks(3) {
        let n = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for i in 0..4 {
            text.push(match i <= three.len() {
                true => LETTERS[(n >> (18 - 6 * i) & 63) as usize] as char,
                false => '=',
            });
        }
    }
    Ok(text)
}

/// Uploads a file into a folder there, with the date it has. A name that's taken gets a number.
/// `old`: the ids of what's in the folder already. None: `far` said to stop.
pub fn upload(
    account: &str,
    folder: &str,
    file: &Path,
    name: &str,
    old: &std::collections::HashSet<String>,
    far: &mut dyn FnMut(u64) -> bool,
) -> Result<Option<Value>, No> {
    if nextcloud::is(account) {
        return nextcloud::upload(account, folder, file, name, far);
    }
    let when = std::fs::metadata(file)
        .and_then(|m| m.modified())
        .map_err(unkept)?;
    let when = chrono::DateTime::<chrono::Utc>::from(when)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let about = serde_json::json!({"@microsoft.graph.conflictBehavior": "rename",
        "fileSystemInfo": {"lastModifiedDateTime": when}});
    let size = std::fs::metadata(file).map_err(unkept)?.len();
    let mut tries = 0;
    patiently_in(account, &mut |t| {
        tries += 1;
        let url = format!(
            "{}/items/{}:/{}:/createUploadSession",
            cloud::drive(t, drive_id(account).as_deref()),
            cloud::part(folder),
            cloud::part(name)
        );
        // (all of it may have come through the first time, and only the answer didn't)
        if tries > 1
            && let Some(v) = cloud::made_there(t, &url, &about, size, old)?
        {
            return Ok(Some(v));
        }
        cloud::upload(t, &url, about.clone(), file, old, far)
    })
}

/// What was uploaded is in the library: each as OneDrive says it is now, the folder it went to and
/// the file it's from, which tells more. Says which they are.
pub fn uploaded(
    lib: &Library,
    account: &str,
    these: &[(Value, String, PathBuf)],
) -> Vec<(String, Far)> {
    let dirs: std::collections::BTreeSet<&String> = these.iter().map(|t| &t.1).collect();
    let mut all: Vec<News> = dirs
        .into_iter()
        .flat_map(|d| new_folders(lib, account, d))
        .collect();
    let (mut out, mut read) = (Vec::new(), Vec::new());
    for (now, dir, file) in these {
        let Some(News::Is(mut c)) = news(now) else {
            continue;
        };
        let Some(p) = &mut c.photo else { continue };
        if let Ok(m) = crate::library::scan::read(file, p.video) {
            p.about = m;
        }
        let path = match dir.as_str() {
            "" => c.name.clone(),
            d => format!("{d}/{}", c.name),
        };
        let far = Far {
            account: account.into(),
            id: c.id.clone(),
            name: c.name.clone(),
            size: p.size,
            modified: p.modified,
            video: p.video,
        };
        read.push((far.clone(), p.about.clone()));
        let _ = lib.let_back(account, &path);
        out.push((path, far));
        all.push(News::Is(c));
    }
    let _ = lib.cloud_news(account, &all);
    note(lib, account, None);
    for (far, m) in &read {
        let _ = lib.tell_whole(far, m);
    }
    out
}

fn dated(f: &Far, item: &str, when: i64) -> Result<Value, No> {
    let when = chrono::DateTime::from_timestamp(when, 0).ok_or_else(strange)?;
    let when = when.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    patiently(f, &mut |t| {
        let what = serde_json::json!({"fileSystemInfo": {"lastModifiedDateTime": when}});
        cloud::patch(t, item, what.clone())
    })
}

fn address(f: &Far, id: &str) -> Result<String, No> {
    Ok(format!(
        "{}/items/{}",
        cloud::drive(&token(&f.account, false)?, drive_id(&f.account).as_deref()),
        cloud::part(id)
    ))
}

/// Writes an edited photo beside the one it's made from; says its path, and which it is.
pub fn write_beside(
    lib: &Library,
    f: &Far,
    path: &str,
    bytes: &[u8],
    ext: &str,
) -> Result<(String, Far), No> {
    let was = lib.cloud_one(&f.account, &f.id).ok().flatten();
    let parent = was.ok_or_else(strange)?.parent;
    let stem = f.name.rsplit_once('.').map_or(f.name.as_str(), |n| n.0);
    let first = crate::storage::files::edited_name(stem, ext);
    let made = if nextcloud::is(&f.account) {
        nextcloud::put_beside(f, &parent, &first, bytes)?
    } else {
        make_beside(f, &parent, &first, bytes)?
    };
    let id = made["id"].as_str().ok_or_else(strange)?.to_string();
    // (of a private one: before it's anywhere in the library)
    let near = |name: &str| match path.rsplit_once('/') {
        Some((d, _)) => format!("{d}/{name}"),
        None => name.to_string(),
    };
    if let Some(name) = made["name"].as_str() {
        let _ = lib.private_too(&f.account, path, &near(name));
    }
    // (a photo with no date of its own is shown by its file's)
    let made = match nextcloud::is(&f.account) {
        true => made,
        false => dated(f, &address(f, &id)?, f.modified).unwrap_or(made),
    };
    let name = made["name"].as_str().ok_or_else(strange)?.to_string();
    let to = near(&name);
    // (one of that name may have been deleted here a moment ago)
    let _ = lib.let_back(&f.account, &to);
    note(lib, &f.account, like(lib, f, bytes, &made));
    let new = Far {
        id,
        name,
        size: bytes.len() as u64,
        ..f.clone()
    };
    Ok((to, new))
}

/// Puts it in that folder of OneDrive, under the first name that's free.
fn make_beside(f: &Far, parent: &str, first: &str, bytes: &[u8]) -> Result<Value, No> {
    let folder = address(f, parent)?;
    let mut n = 1;
    loop {
        let name = match n {
            1 => first.to_string(),
            n => crate::storage::files::numbered(first, n),
        };
        let url = format!(
            "{folder}:/{}:/content?@microsoft.graph.conflictBehavior=fail",
            cloud::part(&name)
        );
        let mut tries = 0;
        let done = patiently(f, &mut |t| {
            tries += 1;
            cloud::put(t, &url, bytes)
        });
        match done {
            Err(e) if e.status == 409 && n < 100 => {
                // (it came through the first time, only the answer didn't? Then it's the very same)
                let long = bytes.len() as u64;
                let there = (tries > 1).then(|| -> Result<_, No> {
                    let at = format!("{folder}:/{}", cloud::part(&name));
                    let v = patiently(f, &mut |t| cloud::json(t, &at))?;
                    if v["size"].as_u64() != Some(long) {
                        return Ok(None);
                    }
                    let id = v["id"].as_str().ok_or_else(strange)?;
                    let at = format!("{}/content", address(f, id)?);
                    let is = patiently(f, &mut |t| cloud::bytes(t, &at, long + 1))?;
                    Ok((is == bytes).then_some(v))
                });
                match there.transpose()?.flatten() {
                    Some(v) => return Ok(v),
                    None => n += 1,
                }
            }
            r => return r,
        }
    }
}

/// Puts new content in its place (OneDrive keeps what it was as an earlier version).
/// Not when it's another one there than `f` says. Gives it as it is now.
pub fn write_over(lib: &Library, f: &Far, bytes: &[u8], when: i64) -> Result<Far, No> {
    let sent = send_over(f, bytes, when)?;
    let now = sent_over(lib, f, bytes, &sent);
    join(lib, &f.account);
    Ok(now)
}

/// Is it still the one that's known here? (It may have been changed on a phone since the last look.)
/// Gives which version it is, to write over that one only.
pub fn same_there(f: &Far) -> Result<Option<String>, No> {
    if nextcloud::is(&f.account) {
        return nextcloud::same_there(f);
    }
    let now = patiently(f, &mut |t| {
        cloud::json(t, &format!("{}?$select={FIELDS},eTag", item(t, f)))
    })?;
    let same = matches!(news(&now), Some(News::Is(Cloud { photo: Some(p), .. }))
        if p.size == f.size && (p.modified - f.modified).abs() <= 1);
    if same {
        return Ok(now["eTag"].as_str().map(String::from));
    }
    Err(changed_there(&f.account))
}

fn changed_there(account: &str) -> No {
    look_again();
    let words = tr!("This photo was changed on OneDrive meanwhile, so it stays as it is there.");
    No {
        status: 412,
        wait: None,
        words: crate::storage::said_of(account, words),
    }
}

/// The sending alone, which can be done for several at a time. `sent_over` is told afterwards.
pub fn send_over(f: &Far, bytes: &[u8], when: i64) -> Result<Value, No> {
    if nextcloud::is(&f.account) {
        return nextcloud::send_over(f, bytes, when);
    }
    let version = same_there(f)?;
    let at = address(f, &f.id)?;
    let mut tries = 0;
    let done = patiently(f, &mut |t| {
        tries += 1;
        cloud::put_over(t, &format!("{at}/content"), bytes, version.as_deref())
    });
    let now = match done {
        Err(e) if e.status == 412 => {
            // (by this very change, if it came through the first time and only the answer didn't)
            let there = (tries > 1).then(|| patiently(f, &mut |t| cloud::json(t, &at)).ok());
            let ours = |v: &Value| v["size"].as_u64() == Some(bytes.len() as u64);
            let same = version.as_deref();
            (there
                .flatten()
                .filter(ours)
                .filter(|v| v["eTag"].as_str() != same))
            .ok_or_else(|| changed_there(&f.account))?
        }
        r => r?,
    };
    Ok(dated(f, &at, when).unwrap_or(now))
}

/// The library knows it too (`join` afterwards). Gives it as it is now.
pub fn sent_over(lib: &Library, f: &Far, bytes: &[u8], sent: &Value) -> Far {
    let mut now = Far {
        size: bytes.len() as u64,
        ..f.clone()
    };
    if let Some(n) = like(lib, f, bytes, sent) {
        if let News::Is(Cloud { photo: Some(p), .. }) = &n {
            (now.size, now.modified) = (p.size, p.modified);
        }
        let _ = lib.cloud_news(&f.account, &[n]);
    }
    now
}

/// Its whole file, when it was fetched already.
pub fn kept(f: &Far) -> Option<PathBuf> {
    whole(f).ok().filter(|p| p.is_file())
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
    nextcloud::tidy();
}

pub(crate) fn trim(dir: &Path, most: u64) {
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

    /// Whether searches look online is one switch for all of Photos, and what was fetched is in one folder: tests that
    /// use these take turns.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn two_names_that_differ_in_capitals_stay_two() {
        let _turn = lock(&TURN);
        let far = |id: &str, name: &str| Far {
            account: "nextcloud:two@example.com".into(),
            id: id.into(),
            name: name.into(),
            size: 1,
            modified: 1,
            video: false,
        };
        let all = [far("1", "A.jpg"), far("2", "a.jpg"), far("3", "10:30.jpg")];
        for f in &all {
            std::fs::write(whole(f).unwrap(), &f.id).unwrap();
        }
        for f in &all {
            let file = kept(f).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), f.id);
            assert_eq!(
                std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
                1
            );
        }
        std::fs::remove_dir_all(folder(&all[0], "files").unwrap()).unwrap();
    }

    /// In a folder that Nextcloud's own app keeps, a file can be there and only online all the same.
    #[cfg(windows)]
    #[test]
    fn an_online_only_file_uses_the_servers_picture() {
        let _turn = lock(&TURN);
        use crate::library::cloud::{Cloud, News, Photo};
        let d = tempfile::tempdir().unwrap();
        let (root, library) = (d.path().join("Nextcloud"), d.path().join("library.db"));
        std::fs::create_dir_all(root.join("Trips")).unwrap();
        let (file, other) = (root.join("Trips/a.jpg"), root.join("Trips/b.jpg"));
        for f in [&file, &other] {
            std::fs::write(f, b"not a picture").unwrap();
            crate::storage::files::tests::make_online_only(f);
        }
        let me = "nextcloud:synced@example.com";
        let lib = Library::open(&library).unwrap();
        let news = |id: &str, parent: &str, name: &str, photo: Option<Photo>| {
            let (id, parent, name) = (id.into(), parent.into(), name.into());
            News::Is(Cloud {
                id,
                parent,
                name,
                photo,
            })
        };
        let photo = Photo {
            size: 13,
            modified: 100,
            ..Photo::default()
        };
        lib.set_cloud_from(me, "next", "top", true).unwrap();
        lib.cloud_news(
            me,
            &[
                news("7", "top", "Trips", None),
                news("8", "7", "a.jpg", Some(photo)),
            ],
        )
        .unwrap();
        let was = std::mem::replace(
            &mut *lock(&PLACES),
            (vec![(me.into(), root.clone())], Some(library)),
        );
        let is = listed(&file).unwrap();
        assert!(is.id == "8" && is.account == me && is.name == "a.jpg" && is.size == 13);
        assert!(listed(&other).is_none(), "the server doesn't list it");
        assert!(listed(&root.join("Trips")).is_none() && listed(d.path()).is_none());
        // (its picture came once: it's shown without the file)
        let kept = preview_file(&is).unwrap();
        image::RgbImage::new(40, 30)
            .save_with_format(&kept, image::ImageFormat::Jpeg)
            .unwrap();
        crate::glance::set(true);
        let th = crate::engine::thumbnailify::Thumbnailer::build(&d.path().join("cache"));
        let seen = crate::glance::small(&th, &file).look(0, |i| i.width());
        crate::glance::set(false);
        *lock(&PLACES) = was;
        std::fs::remove_file(kept).unwrap();
        assert_eq!(seen, Some(40));
        assert!(
            crate::storage::files::is_online_only(&file),
            "it wasn't read"
        );
    }

    #[test]
    fn the_sum_is_the_one_onedrive_makes() {
        let sum = |b: &[u8]| sum_of(&mut &b[..]).unwrap();
        assert_eq!(sum(b""), "AAAAAAAAAAAAAAAAAAAAAAAAAAA=");
        assert_eq!(sum(&[0x4a]), "SgAAAAAAAAAAAAAAAQAAAAAAAAA=");
        assert_eq!(sum(&[0xb5, 0xb4]), "taAFAAAAAAAAAAAAAgAAAAAAAAA=");
        let long: Vec<u8> = (0..400_000u32).map(|i| (i * 7 % 251) as u8).collect();
        // (bit by bit, as it's described)
        let mut slow = [0u8; 20];
        for (i, b) in long.iter().enumerate() {
            for bit in (0..8).filter(|bit| b >> bit & 1 == 1) {
                let at = (i * 11 + bit) % 160;
                slow[at / 8] ^= 1 << (at % 8);
            }
        }
        for (o, l) in slow[12..].iter_mut().zip((long.len() as u64).to_le_bytes()) {
            *o ^= l;
        }
        let mut again = slow.to_vec();
        again.push(0);
        assert_eq!(sum(&long).len(), 28);
        // (the first three bytes are the first four letters)
        let n = u32::from_be_bytes([0, again[0], again[1], again[2]]);
        let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let first: String = (0..4)
            .map(|i| letters[(n >> (18 - 6 * i) & 63) as usize] as char)
            .collect();
        assert_eq!(&sum(&long)[..4], first);
    }

    #[test]
    fn only_the_same_content_is_there_already() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("Scan.tif");
        std::fs::write(&f, b"mine").unwrap();
        let there = |name: &str, hash: Option<&[u8]>| There {
            id: "1".into(),
            name: name.into(),
            size: 4,
            modified: 100,
            hash: hash.map(|h| sum_of(&mut &h[..]).unwrap()),
        };
        let is = |t: There, when: i64| already_there(&[t], "Scan.tif", &f, 4, when).is_some();
        assert!(!is(there("Scan 1.tif", Some(b"else")), 100));
        assert!(!is(there("Scan.tif", Some(b"else")), 100));
        assert!(is(there("scan 1.tif", Some(b"mine")), 500));
        assert!(is(there("Scan (2).tif", Some(b"mine")), 100));
        assert!(!is(there("Scans.tif", Some(b"mine")), 100));
        // (not told what's in it)
        assert!(is(there("Scan.tif", None), 101) && !is(there("Scan 1.tif", None), 100));
        assert!(!is(there("Scan.tif", None), 200));
    }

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

        let gone = |v: Value| matches!(news(&v), Some(News::Gone(_) | News::Other(_)));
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
    fn neighbours_in_a_folder_are_asked_for_together() {
        let names: Vec<String> = (0..1000).map(|n| format!("IMG_{n:04}.jpg")).collect();
        let of = |w: &[usize]| {
            let w: Vec<&str> = w.iter().map(|n| names[*n].as_str()).collect();
            stretches(&names, &w.into_iter().collect())
        };
        let near: Vec<usize> = (300..360).chain([5, 900]).collect();
        assert_eq!(of(&near), [(names[300].clone(), names[359].clone())]);
        // (never more than 200 names in one)
        let wide: Vec<usize> = (0..400).step_by(10).collect();
        let got = of(&wide);
        assert_eq!(got[0], (names[0].clone(), names[190].clone()));
        assert_eq!(got.len(), 2);
        assert!(of(&[1, 200, 500]).is_empty());
    }

    #[test]
    fn what_was_looked_at_longest_ago_goes_first() {
        let d = tempfile::tempdir().unwrap();
        for (n, name) in ["old", "mid", "new"].iter().enumerate() {
            let dir = d.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("p.jpg"), [0; 100]).unwrap();
            let when = SystemTime::UNIX_EPOCH + Duration::from_secs(n as u64 * 100 + 100);
            crate::storage::files::set_date(&dir.join("p.jpg"), when).unwrap();
        }
        std::fs::write(d.path().join("coming.new"), [0; 10]).unwrap();
        let left = d.path().join("x.0.new");
        std::fs::write(&left, [0; 10]).unwrap();
        crate::storage::files::set_date(&left, SystemTime::UNIX_EPOCH).unwrap();
        trim(d.path(), 200);
        assert!(!d.path().join("old").exists(), "with its folder");
        assert!(d.path().join("mid/p.jpg").exists() && d.path().join("new/p.jpg").exists());
        assert!(!left.exists() && d.path().join("coming.new").exists());
    }

    /// Answers as OneDrive would, by the name of what's asked for. Hands over each question.
    fn made_up(answers: impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + 'static) -> (String, Asked) {
        use std::io::{BufRead, Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", server.local_addr().unwrap());
        let (tell, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for c in server.incoming() {
                let mut c = std::io::BufReader::new(c.unwrap());
                let (mut first, mut long) = (String::new(), 0);
                c.read_line(&mut first).unwrap();
                loop {
                    let mut l = String::new();
                    c.read_line(&mut l).unwrap();
                    let l = l.trim().to_lowercase();
                    if let Some(n) = l.strip_prefix("content-length:") {
                        long = n.trim().parse().unwrap();
                    }
                    if l.is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; long];
                c.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let (status, answer) = answers(&first, &body);
                let _ = tell.send((first, body));
                let head = format!(
                    "HTTP/1.1 {status} x\r\nRetry-After: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    answer.len()
                );
                let c = c.get_mut();
                c.write_all(head.as_bytes()).unwrap();
                c.write_all(&answer).unwrap();
            }
        });
        (at, asked)
    }
    type Asked = std::sync::mpsc::Receiver<(String, String)>;

    /// One test: how long OneDrive wants to be left alone counts for all of Photos.
    #[test]
    fn searches_only_read_and_live_with_every_answer() {
        let _turn = lock(&TURN);
        use crate::glance::{Glance, fetched};
        let mut photo = Vec::new();
        image::RgbImage::new(8, 6)
            .write_to(
                &mut std::io::Cursor::new(&mut photo),
                image::ImageFormat::Png,
            )
            .unwrap();
        let tired = std::sync::atomic::AtomicUsize::new(0);
        let (at, asked) = made_up(move |line, body| {
            let is = |name: &str| line.contains(&format!("/items/{name}/"));
            if line.contains("$batch") {
                let v: Value = serde_json::from_str(body).unwrap();
                let one = |r: &Value| {
                    let url = r["url"].as_str().unwrap();
                    let sum = json!({"hashes": {"quickXorHash": "sum"}});
                    let (status, body) = match url {
                        u if u.contains("same") => (200, json!({"size": 7, "file": sum})),
                        u if u.contains("changed") => (200, json!({"size": 8, "file": sum})),
                        u if u.contains("silent") => (200, json!({"size": 7, "file": {}})),
                        _ => (404, json!({"error": {}})),
                    };
                    json!({"id": r["id"], "status": status, "body": body})
                };
                let all: Vec<Value> = v["requests"].as_array().unwrap().iter().map(one).collect();
                return (200, json!({"responses": all}).to_string().into_bytes());
            }
            match () {
                () if is("fine") => (200, photo.clone()),
                () if is("junk") => (200, b"<html>".to_vec()),
                () if is("gone") => (404, b"{}".to_vec()),
                () if is("down") => (500, b"oh".to_vec()),
                () if is("out") => (401, b"{}".to_vec()),
                // (too much was asked: once, then it's fine)
                () => match tired.fetch_add(1, Ordering::Relaxed) {
                    0 => (429, b"{}".to_vec()),
                    _ => (200, photo.clone()),
                },
            }
        });
        let far = |id: &str| Far {
            account: at.clone(),
            id: id.into(),
            name: "a.jpg".into(),
            size: 7,
            modified: 1,
            video: false,
        };
        crate::glance::set(true);
        for big in [None, Some(BIG)] {
            let look = |id: &str| fetched(far(id), big);
            assert!(matches!(look("fine"), Glance::Is(i) if i.width() == 8));
            assert!(matches!(look("junk"), Glance::Never));
            assert!(matches!(look("gone"), Glance::Never));
            assert!(matches!(look("down"), Glance::Later));
        }
        // its preview is kept, and isn't asked for again
        let before = asked.try_iter().count();
        assert_eq!(before, 8);
        assert!(matches!(fetched(far("fine"), None), Glance::Is(_)));
        assert_eq!(asked.try_iter().count(), 0);
        // what adds up: only where it's as it was, and OneDrive says so
        let them = ["same", "changed", "silent", "gone"].map(far);
        let got = sums(&them);
        assert_eq!(got, HashMap::from([("same".into(), "sum".into())]));
        // asked to wait: it does, and nothing else is asked meanwhile
        let from = Instant::now();
        let no = glimpse(&far("busy"), Some(BIG)).unwrap_err();
        assert_eq!(no.status, 429);
        assert!(busy());
        assert_eq!(glimpse(&far("fine2"), None).unwrap_err().status, 429);
        assert!(sums(&them).is_empty());
        let all: Vec<_> = asked.try_iter().collect();
        assert_eq!(all.len(), 2, "the sums, and the one that was too much");
        assert!(matches!(fetched(far("busy"), Some(BIG)), Glance::Is(_)));
        assert!(from.elapsed() > Duration::from_millis(700));
        // it only ever reads
        for (line, body) in &all {
            if line.starts_with("POST /$batch ") {
                let v: Value = serde_json::from_str(body).unwrap();
                let mut them = v["requests"].as_array().unwrap().iter();
                assert!(them.all(|r| r["method"] == "GET"));
            } else {
                assert!(line.starts_with("GET "), "{line}");
            }
        }
        // signed out: not asked for each photo
        assert!(matches!(fetched(far("out"), None), Glance::Later));
        let n = asked.try_iter().count();
        assert!(matches!(fetched(far("fine3"), None), Glance::Later));
        assert!(n <= 3 && asked.try_iter().count() == 0);
        // no connection
        let mut nowhere = far("fine");
        nowhere.account = "http://127.0.0.1:1".into();
        assert!(matches!(fetched(nowhere, Some(BIG)), Glance::Later));
        crate::glance::set(false);
        let _ = std::fs::remove_dir_all(cache());
    }
}
