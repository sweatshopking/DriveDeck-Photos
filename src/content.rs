// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search by what's in the photos, once it's turned on: looks at them in the background (gently,
//! on this PC only, not on battery), and finds those a phrase fits.

use drivedeck_core::tr;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::engine::thumbnailify::Thumbnailer;
use crate::engine::{content, fetch, thumbs};
use crate::glance;
use crate::library::Library;
use crate::looker::{Looker, News, Round};
use crate::people::Place;

static LOOKER: Looker = Looker::new();

/// Looks at the photos and videos of these places that weren't looked at yet. While it's at it
/// already, it just goes round again.
pub fn start(library: PathBuf, places: Vec<Place>, tell: impl Fn(News) + Send + 'static) {
    LOOKER.start(places, move |round, tell| look(&library, round, tell), tell);
}

/// Stops, and leaves nothing: what was seen in the photos, and the fetched files.
pub fn forget(library: &Path) -> Result<(), String> {
    LOOKER.stop();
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

fn look(library: &Path, round: &Round, tell: &impl Fn(News)) -> Result<(), String> {
    let dir = fetch::folder();
    if !content::ready(&dir) && !round.fetch(tell, |far| content::get(&dir, far))? {
        return Ok(());
    }
    let no = |e: rusqlite::Error| e.to_string();
    let lib = Library::open(library).map_err(no)?;
    let todo = round.there(lib.to_see(glance::online_too()).map_err(no)?);
    if todo.is_empty() {
        return Ok(());
    }
    let looks = content::Looks::open(&dir)?;
    let small = Thumbnailer::build(&thumbs::cache_dir());
    let look = |file: &Path| {
        // (the small picture is plenty, and the timeline wants it anyway)
        glance::small(&small, file).look(Vec::new(), |i| {
            let row = looks.look(&i.to_rgb8());
            row.map(|r| content::small(&r)).unwrap_or_default()
        })
    };
    round.each(&todo, tell, look, |some| {
        lib.batch(|l| some.iter().try_for_each(|(t, row)| l.put_seen(t, row)))
            .map(|()| STALE.store(true, Ordering::Release))
            .map_err(no)
    })?;
    lib.tell_kinds().map_err(no)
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
