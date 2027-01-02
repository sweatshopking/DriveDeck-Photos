// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stacks in the timeline: a burst, or a RAW and its JPEG, shown as one photo. Only where every
//! photo is shown anyway: albums, people and searches show each one that belongs there.

use super::*;
use crate::together::{self, Stack};
use drivedeck_core::tr;

#[derive(Default)]
pub(super) struct Stacks {
    pub on: bool,
    all: Vec<Stack>,
    /// Which stack each photo is of.
    of: HashMap<i64, usize>,
    /// The ones that another stands for.
    hidden: HashSet<i64>,
    /// The ones chosen to show, and the ones taken apart.
    tops: HashSet<i64>,
    apart: HashSet<i64>,
}

impl Stacks {
    pub fn new(on: bool) -> Self {
        Stacks {
            on,
            ..Default::default()
        }
    }

    pub fn chosen(&mut self, (tops, apart): (HashSet<i64>, HashSet<i64>)) {
        (self.tops, self.apart) = (tops, apart);
    }

    fn with(&self, id: i64) -> Option<&Stack> {
        self.of.get(&id).map(|i| &self.all[*i])
    }
}

/// Finds them again, and which one stands for each: the one you chose, else a favourite, else the
/// first.
pub(super) fn restack(s: &mut State) {
    let st = &mut s.stacks;
    st.all = if st.on {
        together::stacks(&s.all)
    } else {
        Vec::new()
    };
    st.all
        .retain(|k| !k.items.iter().any(|i| st.apart.contains(i)));
    st.of.clear();
    st.hidden.clear();
    for (n, k) in st.all.iter().enumerate() {
        let first = |of: &HashSet<i64>| k.items.iter().find(|i| of.contains(i));
        let top = first(&st.tops).or(first(&s.hearts)).unwrap_or(&k.items[0]);
        for i in &k.items {
            st.of.insert(*i, n);
            if i != top {
                st.hidden.insert(*i);
            }
        }
    }
}

/// The timeline shows each stack as one photo now. (Not among those with stars: the one that has them
/// needn't be the one that stands for the others.)
fn folded(s: &State) -> bool {
    // (what Moments is searched for has nothing to do with a folder's page)
    let all = s.album.is_none()
        && s.person.is_none()
        && s.stars == 0
        && s.category == 0
        && s.query.trim().is_empty();
    s.lot.is_none() && (all || s.items_of.is_some())
}

/// Leaves one of each stack.
pub(super) fn fold(s: &mut State) {
    if !s.stacks.hidden.is_empty() && folded(s) {
        let hidden = &s.stacks.hidden;
        s.items.retain(|i| !hidden.contains(&i.id));
    }
}

/// How many a photo in the timeline stands for: 0 for one that's by itself.
pub(super) fn count(s: &State, id: i64) -> i32 {
    match s.stacks.with(id) {
        Some(k) if folded(s) => k.items.len() as i32,
        _ => 0,
    }
}

/// What's done to a stack in the timeline is done to all of it.
pub(super) fn whole(s: &State, ids: Vec<i64>) -> Vec<i64> {
    if s.stacks.all.is_empty() || !folded(s) {
        return ids;
    }
    ids.into_iter()
        .flat_map(|id| s.stacks.with(id).map_or(vec![id], |k| k.items.clone()))
        .collect()
}

/// The other half of a RAW and its JPEG, which keeps the same name.
pub(super) fn other_half(s: &State, id: i64) -> Option<Target> {
    let k = s.stacks.with(id).filter(|k| k.raw)?;
    let other = k.items.iter().copied().find(|i| *i != id)?;
    let i = s.all.iter().find(|i| i.id == other)?;
    Some(Target {
        account: i.account.clone(),
        root: s.roots.get(&i.account)?.clone(),
        path: i.path.clone(),
    })
}

/// They're all of one stack: no copies of each other.
pub(super) fn is_one(s: &State, ids: impl Iterator<Item = i64>) -> bool {
    let of: HashSet<Option<&usize>> = ids.map(|i| s.stacks.of.get(&i)).collect();
    of.len() == 1 && !of.contains(&None)
}

/// What the viewer says of the opened photo.
pub(super) fn tell(s: &State, ui: &PhotosWindow, id: i64) {
    let k = s.stacks.with(id);
    ui.set_v_stack(k.map_or(0, |k| k.items.len() as i32));
    ui.set_v_unfolded(k.is_some() && s.lot.is_some());
    ui.set_v_stack_text(
        match k {
            Some(k) if k.raw => tr!("RAW + JPEG"),
            Some(k) => tr!("{n} shot" | "{n} shots" % k.items.len()),
            None => String::new(),
        }
        .into(),
    );
}

/// All of the opened photo's stack, one after the other; or back to all photos.
fn unfold(s: &mut State, ui: &PhotosWindow, id: i64) {
    let Some(ids) = s.stacks.with(id).map(|k| k.items.clone()) else {
        return;
    };
    if s.lot.is_none() {
        return copies_page::look(s, ui, ids.into_iter().collect(), Some(id));
    }
    copies_page::looked(s, ui);
    if let Some(i) = s.items.iter().position(|i| ids.contains(&i.id)) {
        super::open(s, ui, i);
    }
}

/// Opens one that another stands for.
pub(super) fn open_hidden(s: &mut State, ui: &PhotosWindow, id: i64) -> bool {
    if s.stacks.hidden.contains(&id) {
        unfold(s, ui, id);
        return true;
    }
    false
}

/// On or off, as on another computer.
pub(super) fn take(s: &mut State, ui: &PhotosWindow, st: &crate::settings::Settings) {
    s.stacks.on = !st.no_stacks;
    ui.set_stacks_on(s.stacks.on);
    again(s, ui);
}

/// The timeline, once the stacks changed.
fn again(s: &mut State, ui: &PhotosWindow) {
    restack(s);
    apply_filter(s);
    ui.set_content_height(s.layout.height + 140.0);
    show(s, ui);
    if let Some(i) = s.viewing {
        let id = s.items[i].id;
        tell(s, ui, id);
        show_strip(s, ui);
    }
}

fn say(ui: &PhotosWindow, what: &str, undo: bool) {
    ui.set_note(what.into());
    ui.set_note_undo(undo);
}

pub(super) fn connect(ui: &PhotosWindow) {
    ui.on_unfold(|| {
        with(|s, ui| {
            if let Some(i) = s.viewing {
                let id = s.items[i].id;
                unfold(s, ui, id);
            }
        });
    });
    ui.set_stacks_on(!crate::settings::load().no_stacks);
    ui.on_toggle_stacks(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.no_stacks = !st.no_stacks;
            crate::settings::save(&st);
            s.stacks.on = !st.no_stacks;
            ui.set_stacks_on(s.stacks.on);
            again(s, ui);
        });
    });
    ui.on_stack_does(|what, id| {
        with(|s, ui| {
            let id = i64::from(id);
            let Some(ids) = s.stacks.with(id).map(|k| k.items.clone()) else {
                return;
            };
            match what {
                // this one stands for them
                18 => {
                    if quick(|l| l.set_stacked(&ids, Some(id))).is_none() {
                        return say(ui, &tr!("That couldn't be saved"), false);
                    }
                    for i in &ids {
                        s.stacks.tops.remove(i);
                    }
                    s.stacks.tops.insert(id);
                    known_changed();
                    again(s, ui);
                    say(ui, &tr!("This one is shown for the stack now"), false);
                }
                // they're photos of their own
                19 => {
                    if quick(|l| l.set_stacked(&ids, None)).is_none() {
                        return say(ui, &tr!("That couldn't be saved"), false);
                    }
                    s.stacks.apart.extend(&ids);
                    known_changed();
                    if s.lot.is_some() {
                        copies_page::looked(s, ui);
                        s.viewing = s.items.iter().position(|i| i.id == id);
                    }
                    again(s, ui);
                    if let Some(i) = s.items.iter().position(|i| i.id == id)
                        && ui.get_viewing()
                    {
                        super::open(s, ui, i);
                    }
                    s.done.push(Change::Apart(ids));
                    say(ui, &tr!("They're shown apart now"), true);
                }
                // the others can go
                _ => {
                    let others: Vec<i64> = ids.into_iter().filter(|i| *i != id).collect();
                    ui.set_ask_title(
                        match others.len() {
                            1 => tr!("Delete the other one?"),
                            n => tr!("Keep this one and delete the other {}?", n),
                        }
                        .into(),
                    );
                    let text = where_deleted_go(s, &those(&s.all, &others));
                    ui.set_ask_text(text.into());
                    ui.set_ask_error("".into());
                    ui.set_ask_name("".into());
                    s.copies.asking = false;
                    s.asked_for = others;
                    ui.set_ask(1);
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_photo_with_stars_is_shown_when_those_are_asked_for() {
        let shot = |id: i64| Item {
            id,
            path: format!("{id}.jpg"),
            when: 1000 + id / 2,
            dated: true,
            model: Some("Camera".into()),
            ..Item::default()
        };
        let mut s = State::new(None, Default::default());
        s.stacks = Stacks::new(true);
        s.all = [4, 3, 2, 1].map(shot).to_vec();
        restack(&mut s);
        let shown = |s: &mut State| {
            apply_filter(s);
            s.items.iter().map(|i| i.id).collect::<Vec<_>>()
        };
        assert_eq!(shown(&mut s), [1], "a burst is one photo");
        assert_eq!((count(&s, 1), whole(&s, vec![1]).len()), (4, 4));
        // the third of them is the good one
        s.marks.stars.insert(3, 5);
        s.stars = 5;
        assert_eq!(shown(&mut s), [3]);
        // (and what's done to it is done to it alone)
        assert_eq!((count(&s, 3), whole(&s, vec![3])), (0, vec![3]));
        s.stars = 0;
        assert_eq!(shown(&mut s), [1]);
    }
}
