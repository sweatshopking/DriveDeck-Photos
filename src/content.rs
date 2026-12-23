// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search by what's in the photos, once it's turned on: looks at them in the background (gently,
//! on this PC only, not on battery), and finds those a phrase fits.

use drivedeck_core::tr;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::engine::thumbnailify::Thumbnailer;
use crate::engine::{content, fetch, thumbs};
use crate::library::Library;
use crate::library::people::ToLook;
use crate::people::{Place, on_battery_now, stand_back};

/// How it's going.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// What it needs is being fetched, 0 to 1.
    Fetching(f32),
    ToGo(usize),
    Waiting,
    Done,
    Problem(String),
}

static RUN: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
static PLACES: Mutex<Vec<Place>> = Mutex::new(Vec::new());

/// Looks at the photos and videos of these places that weren't looked at yet. While it's at it
/// already, it just goes round again.
pub fn start(library: PathBuf, places: Vec<Place>, tell: impl Fn(News) + Send + 'static) {
    *PLACES.lock().unwrap() = places;
    AGAIN.store(true, Ordering::SeqCst);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            let run = RUN.load(Ordering::SeqCst);
            let mut fine = true;
            while AGAIN.swap(false, Ordering::SeqCst) && on(run) {
                if let Err(e) = look(&library, run, &tell) {
                    tell(News::Problem(e));
                    fine = false;
                    break;
                }
            }
            BUSY.store(false, Ordering::SeqCst);
            // (another start may have come just as this one ended)
            if AGAIN.load(Ordering::SeqCst) && !BUSY.swap(true, Ordering::SeqCst) {
                continue;
            }
            if fine && on(run) {
                tell(News::Done);
            }
            break;
        }
    });
}

/// Stops, and waits for it (a photo's time). Not on the window's thread.
pub fn stop() {
    // (each time round: one that was started again meanwhile stops too)
    loop {
        RUN.fetch_add(1, Ordering::SeqCst);
        AGAIN.store(false, Ordering::SeqCst);
        if !BUSY.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Stops, and leaves nothing: what was seen in the photos, and the fetched files.
pub fn forget(library: &Path) -> Result<(), String> {
    stop();
    // (a round that's bringing some in ends first)
    let _alone = crate::results::alone();
    // (turned on again meanwhile: it all stays)
    if crate::settings::load().content {
        return Ok(());
    }
    *READER.lock().unwrap_or_else(|e| e.into_inner()) = None;
    content::forget(&fetch::folder());
    Library::open(library)
        .and_then(|l| l.forget_seen())
        .map_err(|e| e.to_string())
}

fn on(run: u64) -> bool {
    RUN.load(Ordering::SeqCst) == run
}

fn look(library: &Path, run: u64, tell: &(impl Fn(News) + Send)) -> Result<(), String> {
    let dir = fetch::folder();
    if !content::ready(&dir) {
        let mut said = -1.0;
        content::get(&dir, &mut |far| {
            if far - said >= 0.01 {
                said = far;
                tell(News::Fetching(far));
            }
            on(run)
        })?;
        if !on(run) {
            return Ok(());
        }
    }
    let no = |e: rusqlite::Error| e.to_string();
    let lib = Library::open(library).map_err(no)?;
    let places: HashMap<String, (PathBuf, Vec<String>)> = {
        let p = PLACES.lock().unwrap();
        p.iter()
            .map(|(a, r, k)| (a.clone(), (r.clone(), k.clone())))
            .collect()
    };
    let todo: Vec<(ToLook, PathBuf)> = lib
        .to_see()
        .map_err(no)?
        .into_iter()
        .filter_map(|t| {
            let (root, out) = places.get(&t.account)?;
            let left_out = crate::storage::sources::is_out(out, &t.path);
            let file = root.join(&t.path);
            (!left_out).then_some((t, file))
        })
        .collect();
    if todo.is_empty() {
        return Ok(());
    }
    tell(News::ToGo(todo.len()));
    let looks = content::Looks::open(&dir)?;
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 4)
        .clamp(1, 4);
    let (send, seen) = mpsc::sync_channel::<(usize, Option<Vec<u8>>)>(32);
    std::thread::scope(|s| {
        // (its own here: should this end early, the threads see that nobody listens any more)
        let seen = seen;
        for _ in 0..threads {
            let (send, next, todo, looks) = (send.clone(), &next, &todo, &looks);
            s.spawn(move || {
                stand_back();
                let small = Thumbnailer::build(&thumbs::cache_dir());
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((_, file)) = todo.get(i) else { break };
                    while on(run) && on_battery_now() {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                    if !on(run) || send.send((i, look_at(looks, &small, file))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        let (mut some, mut left) = (Vec::new(), todo.len());
        let mut said = Instant::now();
        let keep = |some: &mut Vec<(usize, Vec<u8>)>| {
            if some.is_empty() || !on(run) {
                return Ok(());
            }
            lib.batch(|l| {
                some.drain(..)
                    .try_for_each(|(i, row)| l.put_seen(&todo[i].0, &row))
            })
            .map(|()| STALE.store(true, Ordering::Release))
        };
        loop {
            match seen.recv_timeout(Duration::from_secs(1)) {
                Ok((i, row)) => {
                    left -= 1;
                    some.extend(row.map(|r| (i, r)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if some.len() >= 32 {
                keep(&mut some).map_err(no)?;
            }
            if said.elapsed() > Duration::from_millis(900) {
                said = Instant::now();
                tell(if on_battery_now() {
                    News::Waiting
                } else {
                    News::ToGo(left)
                });
            }
        }
        keep(&mut some).map_err(no)
    })
}

/// One photo's row; empty where it can't be shown. None: the file isn't there now (a drive that
/// isn't plugged in), or can't be shown yet: another time.
fn look_at(looks: &content::Looks, small: &Thumbnailer, file: &Path) -> Option<Vec<u8>> {
    if !file.exists() || crate::need::kind(file).is_some_and(|k| !crate::need::works(k)) {
        return None;
    }
    // (the small picture is plenty, and the timeline wants it anyway)
    let img = thumbs::large(small, file).and_then(|f| image::open(f).ok());
    // (the photo is fine, but its small picture couldn't be kept; or the drive went)
    if img.is_none() && !small.is_failed(file) {
        return None;
    }
    Some(
        img.and_then(|i| looks.look(&i.to_rgb8()))
            .map(|r| content::small(&r))
            .unwrap_or_default(),
    )
}

/// What reading a phrase needs: kept for a while after a search, then let go (350 MB).
struct Reader {
    reads: content::Reads,
    rows: Vec<(i64, Vec<u8>)>,
    used: Instant,
}
static READER: Mutex<Option<Reader>> = Mutex::new(None);
/// More photos were looked at since the rows were read.
static STALE: AtomicBool = AtomicBool::new(false);
const KEPT: Duration = Duration::from_secs(120);

/// Rows came from another computer.
pub fn more() {
    STALE.store(true, Ordering::Release);
}

/// The photos and videos each phrase fits. Not on the window's thread.
pub fn find(library: &Path, phrases: &[&str]) -> Result<Vec<HashSet<i64>>, String> {
    let dir = fetch::folder();
    let mut r = READER.lock().unwrap_or_else(|e| e.into_inner());
    if !content::ready(&dir) {
        return Err(tr!("not there yet"));
    }
    let rows = || -> Result<Vec<(i64, Vec<u8>)>, String> {
        Library::open(library)
            .and_then(|l| l.seen())
            .map_err(|e| e.to_string())
    };
    if r.is_none() {
        STALE.store(false, Ordering::Release);
        *r = Some(Reader {
            reads: content::Reads::open(&dir)?,
            rows: rows()?,
            used: Instant::now(),
        });
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let mut r = READER.lock().unwrap_or_else(|e| e.into_inner());
                if r.as_ref().is_none_or(|r| r.used.elapsed() > KEPT) {
                    *r = None;
                    break;
                }
            }
        });
    }
    let Some(r) = r.as_mut() else {
        return Err(tr!("not there"));
    };
    if STALE.swap(false, Ordering::AcqRel) {
        r.rows = rows()?;
    }
    r.used = Instant::now();
    Ok(phrases
        .iter()
        .map(|p| {
            let Some(like) = r.reads.read(p) else {
                return HashSet::new();
            };
            r.rows
                .iter()
                .filter(|(_, row)| content::alike(&like, row) > content::ALIKE)
                .map(|(id, _)| *id)
                .collect()
        })
        .collect())
}
