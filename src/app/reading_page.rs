// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search by the words in the photos: its switch in Options, how it's going, what it adds to the
//! search, the receipts, and copying what a photo says. And the switch that lets the searches look at
//! photos that are only online.

use super::*;
use crate::library::read::Read;
use crate::looker::News;
use crate::reading;
use drivedeck_core::tr;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Reading {
    on: bool,
    read: Read,
    /// When it was last taken from the library.
    fresh: Option<Instant>,
}

impl Reading {
    pub fn new(on: bool) -> Self {
        Reading {
            on,
            ..Self::default()
        }
    }

    /// These are private now.
    pub fn leave_out(&mut self, private: &HashSet<i64>) {
        for id in private {
            self.read.words.remove(id);
            self.read.receipts.remove(id);
        }
    }

    pub fn receipts(&self) -> &HashSet<i64> {
        &self.read.receipts
    }
}

pub(super) fn connect(ui: &PhotosWindow) {
    let st = crate::settings::load();
    crate::glance::set(st.look_online);
    let f = ui.global::<F>();
    f.set_reads(st.reading);
    f.set_far(st.look_online);
    f.on_turn_reads(|| {
        with(|s, ui| {
            let on = !s.reading.on;
            let mut st = crate::settings::load();
            st.reading = on;
            crate::settings::save(&st);
            s.reading = Reading::new(on);
            let f = ui.global::<F>();
            f.set_reads(on);
            f.set_reads_line("".into());
            if on {
                return look(s);
            }
            if s.album == Some(ON_RECEIPTS) {
                s.album = None;
            }
            again(s, ui);
            std::thread::spawn(|| {
                if let Err(e) = reading::forget(&library_file()) {
                    crate::note!("forgetting the words in photos: {e}");
                }
                // (turned on again meanwhile: from the start)
                let _ = slint::invoke_from_event_loop(|| {
                    with(|s, _| look(s));
                });
            });
        });
    });
    f.on_turn_far(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.look_online = !st.look_online;
            crate::settings::save(&st);
            crate::glance::set(st.look_online);
            ui.global::<F>().set_far(st.look_online);
            // (those that are off do nothing)
            if st.look_online {
                find_people(s);
                content_page::look(s);
                look(s);
            }
        });
    });
    ui.on_copy_text(|id| {
        with(|s, ui| {
            let text = Library::open(&library_file())
                .and_then(|l| l.text_of(i64::from(id)))
                .unwrap_or_default();
            if let (Some(c), false) = (&mut s.clipboard, text.is_empty()) {
                c.copy(Content::Text(text));
                ui.set_note(tr!("Text copied").into());
                ui.set_note_undo(false);
            }
        });
    });
}

/// Reads what's new, when it's on.
pub(super) fn look(s: &mut State) {
    if !s.reading.on {
        return;
    }
    take(s);
    reading::start(library_file(), looked_in(s), |news| {
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| told(s, ui, news));
        });
    });
}

/// Takes what was read from the library, on a thread of its own.
fn take(s: &mut State) {
    s.reading.fresh = Some(Instant::now());
    std::thread::spawn(|| {
        let read = Library::open(&library_file()).and_then(|l| l.read());
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                // (turned off meanwhile; or it can't be read just now: it stays as it was)
                if let (true, Ok(read)) = (s.reading.on, read)
                    && read != s.reading.read
                {
                    s.reading.read = read;
                    again(s, ui);
                }
            });
        });
    });
}

fn again(s: &mut State, ui: &PhotosWindow) {
    albums::shelves(s);
    apply_filter(s);
    show(s, ui);
}

fn told(s: &mut State, ui: &PhotosWindow, news: News) {
    if !s.reading.on {
        return;
    }
    let line = match &news {
        News::Fetching(far) => tr!(
            "Fetching what it needs, {} % of 52 MB",
            format!("{:.0}", far * 100.0)
        ),
        News::ToGo(n) => tr!("Reading your photos, {} to go", words::grouped(*n)),
        News::Waiting => tr!("Waiting till it's plugged in"),
        News::Done => String::new(),
        News::Problem(e) => e.clone(),
    };
    ui.global::<F>().set_reads_line(line.into());
    // (the first time takes long: what's read by then can be found already)
    let old = |t: Instant| t.elapsed() > std::time::Duration::from_secs(45);
    if news == News::Done || s.reading.fresh.is_none_or(old) {
        take(s);
    }
}

/// Is every word somewhere in what's known of a photo, or in what's written in it?
pub(super) fn fits(s: &State, id: i64, words: &[String]) -> bool {
    let known = s.texts.get(&id).map_or("", String::as_str);
    let read = s.reading.read.words.get(&id).map_or("", String::as_str);
    words
        .iter()
        .all(|w| crate::search::has(known, w) || crate::search::reads(read, w))
}

/// Does it say anything that can be copied?
pub(super) fn says(s: &State, id: i64) -> bool {
    s.reading.read.words.contains_key(&id)
}

/// Some may have been taken out of the receipts, or put back.
pub(super) fn marks_changed(s: &mut State) {
    if !s.reading.on {
        return;
    }
    if let Ok(r) = Library::open(&library_file()).and_then(|l| l.receipts()) {
        s.reading.read.receipts = r;
    }
}
