// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The private place: photos that are nowhere in Photos but there, behind a password. While it's
//! open, those photos are all there is (`State::all`), and the others are put aside; so nothing
//! has to know about it, and nothing can mix them. Any other page closes it, and so does a while
//! without anyone at the mouse or the keys.

use std::cell::Cell;
use std::time::{Duration, Instant, SystemTime};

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
    pub aside: Vec<Item>,
    /// To go in there once there's a password.
    waiting: Vec<i64>,
    /// Made in there (an edited copy): they belong there too.
    made: Vec<Target>,
    /// Looks now and then whether it's to close by itself.
    timer: slint::Timer,
}

impl Private {
    /// Every photo that isn't in there, whether it's open or not. `all`: what's seen now.
    pub fn outside<'a>(&'a self, all: &'a [Item]) -> &'a [Item] {
        if self.open { &self.aside } else { all }
    }

    #[cfg(test)]
    pub fn for_a_test(&mut self, aside: Vec<Item>) {
        (self.open, self.aside) = (true, aside);
    }
}

/// What it can be set to: so many minutes, or never.
const MINUTES: [u32; 5] = [1, 5, 15, 60, 0];
const USUAL: u32 = 5;

/// When something was last touched, and after how long without that it closes. None: it isn't open,
/// or never closes by itself.
#[derive(Clone, Copy)]
struct Quiet {
    /// Two clocks: the first stands still while the computer sleeps, the other can be set back.
    since: (Instant, SystemTime),
    most: Duration,
}

impl Quiet {
    fn new(most: Duration) -> Self {
        Quiet {
            since: (Instant::now(), SystemTime::now()),
            most,
        }
    }

    fn is_over(&self) -> bool {
        let asleep_too = self.since.1.elapsed().unwrap_or_default();
        self.since.0.elapsed().max(asleep_too) >= self.most
    }
}

thread_local!(static QUIET: Cell<Option<Quiet>> = const { Cell::new(None) });

/// The mouse or a key was used. (The first touch after too long doesn't count any more: whoever wakes the
/// computer finds it closed.)
pub(super) fn touched() {
    let Some(q) = QUIET.get() else { return };
    if q.is_over() {
        // (once this touch is dealt with)
        slint::Timer::single_shot(Duration::ZERO, look);
    } else {
        QUIET.set(Some(Quiet::new(q.most)));
    }
}

fn look() {
    let Some(q) = QUIET.get() else { return };
    with(|s, ui| {
        if in_use(s, ui) {
            QUIET.set(Some(Quiet::new(q.most)));
        } else if q.is_over() {
            close_by_itself(s, ui);
        }
    });
}

fn minutes() -> u32 {
    crate::settings::load().private_minutes.unwrap_or(USUAL)
}

/// The next of the choices.
fn after(minutes: u32) -> u32 {
    let at = MINUTES.iter().position(|m| *m == minutes);
    MINUTES[at.map_or(0, |i| i + 1) % MINUTES.len()]
}

/// From now on it closes after so long.
fn watch(s: &mut State) {
    let minutes = minutes();
    let most = Duration::from_secs(u64::from(minutes) * 60);
    QUIET.set((s.private.open && minutes > 0).then(|| Quiet::new(most)));
    if QUIET.get().is_none() {
        return s.private.timer.stop();
    }
    let every = Duration::from_secs(2);
    s.private
        .timer
        .start(slint::TimerMode::Repeated, every, look);
}

/// Is something going on in there that isn't to be cut off? A video that plays (in a slideshow the
/// first time round: it would go on for ever), an edit that isn't saved, a change being made.
fn in_use(s: &State, ui: &PhotosWindow) -> bool {
    let v = ui.global::<V>();
    let plays = v.get_playing() && !v.get_motion();
    let round = ui.global::<S>().get_on() && slideshow::went_round(s);
    plays && !round
        || crate::editor::unsaved(ui)
        || ui.get_busy()
        || ui.global::<W>().get_done() >= 0.0
        || ui.global::<R>().get_done() >= 0.0
        || ui.global::<J>().get_busy()
}

fn close_by_itself(s: &mut State, ui: &PhotosWindow) {
    if !s.private.open {
        return watch(s);
    }
    slideshow::stop(s, ui);
    if ui.get_editing() {
        crate::editor::close(ui);
    }
    // (a question may name one of them)
    ui.invoke_put_away();
    s.private.waiting.clear();
    s.to_print.clear();
    s.album = None;
    s.person = None;
    s.filter = None;
    from_the_top(s, ui);
    ui.set_note(tr!("The private place closed by itself").into());
    ui.set_note_undo(false);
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
    g.set_minutes(minutes() as i32);
    g.on_other_minutes(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            let new = after(st.private_minutes.unwrap_or(USUAL));
            st.private_minutes = Some(new);
            crate::settings::save(&st);
            ui.global::<H>().set_minutes(new as i32);
            watch(s);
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
    s.reading.leave_out(&ids);
    s.private.ids = ids;
    if std::mem::take(&mut s.private.opening) {
        s.private.open = true;
        watch(s);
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
    watch(s);
    // (pages of them may have been opened in another app)
    std::thread::spawn(|| crate::print::clear(Duration::ZERO));
    s.all = std::mem::take(&mut s.private.aside);
    for id in &s.private.ids {
        s.images.remove(id);
        s.small.remove(id);
        s.asked.remove(id);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_after_a_while_also_when_the_computer_slept() {
        let minute = Duration::from_secs(60);
        let mut q = Quiet::new(5 * minute);
        assert!(!q.is_over());
        let ago = |m: u32| Instant::now().checked_sub(m * minute);
        if let Some(long) = ago(6) {
            q.since.0 = long;
            assert!(q.is_over());
        }
        // (asleep: only the clock on the wall went on)
        q.since = (Instant::now(), SystemTime::now() - 6 * minute);
        assert!(q.is_over());
        // (that one was set back)
        q.since = (Instant::now(), SystemTime::now() + 60 * minute);
        assert!(!q.is_over());
    }

    #[test]
    fn the_first_touch_after_too_long_comes_too_late() {
        let old = (Instant::now(), SystemTime::now() - Duration::from_secs(61));
        let most = Duration::from_secs(60);
        QUIET.set(Some(Quiet { since: old, most }));
        touched();
        assert!(QUIET.get().unwrap().is_over());
        let most = Duration::from_secs(120);
        QUIET.set(Some(Quiet { since: old, most }));
        touched();
        assert!(QUIET.get().unwrap().since.1 > old.1);
        QUIET.set(None);
        touched();
        assert!(QUIET.get().is_none(), "it isn't open");
    }

    #[test]
    fn every_choice_comes_round() {
        let mut all = vec![USUAL];
        while all.len() < MINUTES.len() {
            all.push(after(all[all.len() - 1]));
        }
        assert_eq!(after(all[all.len() - 1]), USUAL);
        all.sort_unstable();
        assert_eq!(all, [0, 1, 5, 15, 60]);
        // (one that was set by hand)
        assert_eq!(after(7), 1);
    }
}
