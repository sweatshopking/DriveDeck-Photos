// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search by the words in the photos, once it's turned on: reads them in the background (gently, on
//! this PC only, not on battery). What was read never leaves this computer.

use std::path::{Path, PathBuf};

use image::RgbImage;

use crate::engine::reading::{self, Line, READING, Reader};
use crate::engine::{fetch, thumbs};
use crate::glance;
use crate::library::Library;
use crate::looker::{Looker, News, Round};
use crate::people::Place;

static LOOKER: Looker = Looker::new();

/// Reads the photos of these places that weren't read yet. While it's at it already, it just goes
/// round again.
pub fn start(library: PathBuf, places: Vec<Place>, tell: impl Fn(News) + Send + 'static) {
    LOOKER.start(places, move |round, tell| look(&library, round, tell), tell);
}

/// Stops, and leaves nothing: what was read, and the fetched files.
pub fn forget(library: &Path) -> Result<(), String> {
    LOOKER.stop();
    // (turned on again meanwhile: it all stays)
    if crate::settings::load().reading {
        return Ok(());
    }
    reading::forget(&fetch::folder());
    Library::open(library)
        .and_then(|l| l.forget_read())
        .map_err(|e| e.to_string())
}

fn look(library: &Path, round: &Round, tell: &impl Fn(News)) -> Result<(), String> {
    let dir = fetch::folder();
    if !reading::ready(&dir) && !round.fetch(tell, |far| reading::get(&dir, far))? {
        return Ok(());
    }
    let no = |e: rusqlite::Error| e.to_string();
    let lib = Library::open(library).map_err(no)?;
    let todo = round.there(lib.to_read(glance::online_too()).map_err(no)?);
    if todo.is_empty() {
        return Ok(());
    }
    let reader = Reader::open(&dir)?;
    round.each(
        &todo,
        tell,
        |file| read(&reader, file),
        |some| {
            lib.batch(|l| some.iter().try_for_each(|(t, r)| l.put_read(t, r)))
                .map_err(no)
        },
    )
}

/// What a photo says. None: another time.
fn read(reader: &Reader, file: &Path) -> Option<Vec<Line>> {
    // (its own room, as for faces: a whole photo is held)
    static ROOM: thumbs::Room = thumbs::Room::new(50_000_000);
    let fit = |i: image::DynamicImage| -> RgbImage {
        match i.width().max(i.height()) > READING {
            true => i.thumbnail(READING, READING).into_rgb8(),
            false => i.into_rgb8(),
        }
    };
    let seen = {
        let _place = ROOM.for_photo(file);
        glance::whole(file).look(None, |i| Some(fit(i)))?
    };
    let Some(seen) = seen else {
        return Some(Vec::new());
    };
    let spots = reader.find(&seen).unwrap_or_default();
    if spots.is_empty() {
        return Some(Vec::new());
    }
    // (a preview has room to find lines, but not to read small ones: only then a bigger one is fetched)
    match glance::bigger(file) {
        None => Some(reader.read(&seen, &spots)),
        Some(big) => big.look(None, |i| Some(fit(i))).map(|big| {
            let big = big.as_ref().unwrap_or(&seen);
            reader.read(big, &spots)
        }),
    }
}
