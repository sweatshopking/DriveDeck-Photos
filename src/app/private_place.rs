// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The private place: photos that are nowhere in Photos but there, behind a password. While it's
//! open, those photos are all there is (`State::all`), and the others are put aside; so nothing
//! has to know about it, and nothing can mix them. Any other page closes it.

use super::*;
use crate::private::{Kept, LEAST};
use drivedeck_core::tr;

#[derive(Default)]
pub(super) struct Private {
    pub open: bool,
    /// The password was right: it opens once the library is read.
    opening: bool,
    /// Every photo in it.
    pub ids: HashSet<i64>,
    /// While it's open: the others.
    aside: Vec<Item>,
    /// To go in there once there's a password.
    waiting: Vec<i64>,
    /// Made in there (an edited copy): they belong there too.
    made: Vec<Target>,
}

pub(super) fn connect(ui: &PhotosWindow) {
    let g = ui.global::<H>();
    g.on_enter(|| {
        with(|s, ui| {
            s.private.waiting.clear();
            ask(ui);
        });
    });
    g.on_change(|| {
        with(|s, ui| {
            s.private.waiting.clear();
            ui.global::<H>().set_error("".into());
            ui.global::<H>().set_asks(2);
        });
    });
    g.on_does(|id| {
        with(|s, ui| hide(s, ui, i64::from(id)));
    });
    g.on_typed(|first, again| {
        with(|s, ui| typed(s, ui, first.to_string(), again.to_string()));
    });
}

/// Asks for the password, or for a new one if there's none.
fn ask(ui: &PhotosWindow) {
    // (can't be read just now: no new one over one that may be there)
    let there = quick(|l| l.password()).is_none_or(|k| k.is_some());
    let g = ui.global::<H>();
    g.set_error("".into());
    g.set_asks(if there { 1 } else { 2 });
}

/// Puts photos in, or takes them out while it's open.
fn hide(s: &mut State, ui: &PhotosWindow, id: i64) {
    let ids = stacked::whole(s, about(s, ui, id));
    if ids.is_empty() {
        return;
    }
    if matches!(quick(|l| l.password()), Some(None)) {
        s.private.waiting = ids;
        return ask(ui);
    }
    put(s, ui, ids);
}

fn put(s: &mut State, ui: &PhotosWindow, ids: Vec<i64>) {
    let on = !s.private.open;
    let mut all = ids.clone();
    // (a Live Photo's video goes with it)
    all.extend(ids.iter().filter_map(|i| s.live.get(i)).map(|v| v.id));
    let n = ids.len();
    mark(
        s,
        ui,
        |done| match (done, on, n) {
            (0, ..) => tr!("That didn't work: a photo that's new has to be read first"),
            (_, true, 1) => tr!("Hidden. It's in the private place, on the Albums page"),
            (_, true, n) => tr!(
                "{} hidden. They're in the private place, on the Albums page",
                n
            ),
            (_, false, 1) => tr!("It's with your other photos again"),
            (_, false, n) => tr!("{} are with your other photos again", n),
        },
        |l| Ok(Change::Private(l.set_private(&all, on)?, on)),
    );
    s.selected.clear();
    ui.set_selected(0);
    load();
}

/// A password was typed: to open it, or (twice) a new one.
fn typed(s: &mut State, ui: &PhotosWindow, first: String, again: String) {
    let g = ui.global::<H>();
    let new = g.get_asks() == 2;
    if g.get_busy() {
        return;
    }
    if new && first.chars().count() < LEAST {
        return g.set_error(tr!("At least 4 characters").into());
    }
    if new && first != again {
        return g.set_error(tr!("The two aren't the same").into());
    }
    // (a new one over an old one: only from inside)
    let Some(kept) = quick(|l| l.password()) else {
        return g
            .set_error(tr!("Your library can't be read just now. Try again in a moment").into());
    };
    if new && kept.is_some() && !s.private.open {
        return g.set_asks(1);
    }
    g.set_error("".into());
    g.set_busy(true);
    std::thread::spawn(move || {
        let done = if new {
            Kept::new(&first)
                .map_err(|e| e.to_string())
                .and_then(|k| {
                    Library::open(&library_file())
                        .and_then(|l| l.set_password(&k))
                        .map_err(|e| e.to_string())
                })
                .map(|()| true)
        } else {
            Ok(kept.is_some_and(|k| k.is(&first)))
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                let g = ui.global::<H>();
                g.set_busy(false);
                match done {
                    Err(e) => return g.set_error(tr!("That didn't work: {}", e).into()),
                    Ok(false) => return g.set_error(tr!("That's not it").into()),
                    Ok(true) => {}
                }
                // (closed while it was looked at: it stays closed)
                if g.get_asks() == 0 {
                    return;
                }
                ui.invoke_private_done();
                g.set_there(true);
                let waiting = std::mem::take(&mut s.private.waiting);
                if !waiting.is_empty() {
                    put(s, ui, waiting);
                } else if s.private.open {
                    ui.set_note(tr!("The password is changed").into());
                    ui.set_note_undo(false);
                } else {
                    s.private.opening = true;
                    load_then(|s, ui| {
                        if s.private.open {
                            from_the_top(s, ui);
                        }
                    });
                }
            });
        });
    });
}

/// What was read from the library, without the photos that aren't to be seen now.
pub(super) fn sift(s: &mut State, ids: HashSet<i64>, items: Vec<Item>) -> Vec<Item> {
    s.private.ids = ids;
    if std::mem::take(&mut s.private.opening) {
        s.private.open = true;
        s.view = 0;
        s.album = Some(ON_PRIVATE);
        s.person = None;
        s.filter = None;
    }
    let made = std::mem::take(&mut s.private.made);
    if !made.is_empty() {
        let new: Vec<i64> = items
            .iter()
            .filter(|i| {
                made.iter()
                    .any(|t| t.account == i.account && t.path == i.path)
            })
            .map(|i| i.id)
            .collect();
        quick(|l| l.set_private(&new, true));
        s.private.ids.extend(new);
    }
    let (inside, others): (Vec<Item>, Vec<Item>) = items
        .into_iter()
        .partition(|i| s.private.ids.contains(&i.id));
    if s.private.open {
        s.private.aside = others;
        inside
    } else {
        others
    }
}

/// Something new was made from a photo: in the private place it stays there.
pub(super) fn made(s: &mut State, t: &Target) {
    if s.private.open {
        s.private.made.push(t.clone());
    }
}

/// Closes it when something else is to be shown. True: it was open, and all is as before.
pub(super) fn close(s: &mut State) -> bool {
    if !s.private.open || s.album == Some(ON_PRIVATE) {
        return false;
    }
    s.private.open = false;
    s.all = std::mem::take(&mut s.private.aside);
    for id in &s.private.ids {
        s.images.remove(id);
        s.small.remove(id);
        s.asked.remove(id);
    }
    true
}
