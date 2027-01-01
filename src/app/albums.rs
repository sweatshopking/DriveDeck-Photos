// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Albums page: albums, albums inside them, and albums that hold whatever a search or filter
//! finds; in the order you like.

use super::*;
use crate::library::yours::Rule;
use drivedeck_core::tr;

/// How the album being looked at is told to the window when a search fills it.
pub(super) const FILLS_ITSELF: i32 = -5;

/// The Albums page, and what's asked about.
#[derive(Default)]
pub(super) struct Page {
    /// The album whose albums are shown; 0: the page itself.
    pub inside: i64,
    /// 0 by name, 1 the newest photos first, 2 your own.
    pub order: u8,
    /// The album whose search is being changed.
    pub changing: Option<i64>,
    /// The next name typed is for an album this fills.
    keeping: Option<Rule>,
}

impl Page {
    pub fn new(order: u8) -> Self {
        Page {
            order,
            ..Page::default()
        }
    }
}

pub(super) fn connect(ui: &PhotosWindow) {
    let a = ui.global::<A>();
    a.on_keep(|| {
        with(keep);
    });
    a.on_back(|| {
        with(|s, ui| {
            let up = s.albums.iter().find(|a| a.id == s.page.inside);
            s.page.inside = up.map_or(0, |a| a.inside);
            shelves(s);
            show(s, ui);
            ui.invoke_stacks_to(0);
        });
    });
    a.on_sort(|by| {
        with(|s, ui| {
            order(s, by.clamp(0, 2) as u8);
            shelves(s);
            show(s, ui);
        });
    });
    a.on_shift(|i, by| {
        with(|s, ui| shift(s, ui, i as usize, by));
    });
    a.on_ask_inside(|i| {
        with(|s, ui| {
            let Some((id, name)) = on_page(s, i) else {
                return;
            };
            s.asked_for = vec![id];
            ui.set_ask_title(tr!("Put “{}” in another album", name).into());
            ui.set_ask_text(tr!("It keeps its own photos. The other album shows them too.").into());
            ui.set_ask_error("".into());
            ui.set_ask_name("".into());
            offer(s, ui, "");
            ui.set_ask(14);
        });
    });
    a.on_do_inside(|name| {
        with(|s, ui| put_inside(s, ui, &name));
    });
    a.on_change(|i| {
        with(|s, ui| {
            let Some((id, _)) = on_page(s, i) else {
                return;
            };
            let rule = s.albums.iter().find(|a| a.id == id);
            let Some(r) = rule.and_then(|a| a.rule.clone()) else {
                return;
            };
            (s.album, s.person, s.filter) = (None, r.person, r.folder);
            s.only_here = r.only_here;
            from_the_top(s, ui);
            (s.kind, s.stars, s.only, s.query) = (r.kind, r.stars, r.only, r.query);
            s.category = r.category;
            ui.set_search_text(s.query.as_str().into());
            s.page.changing = Some(id);
            filtered(s, ui);
        });
    });
}

/// The album at this place of the page.
fn on_page(s: &State, i: i32) -> Option<(i64, String)> {
    let f = s.shelves.get(usize::try_from(i).ok()?)?;
    let id = f.prefix.parse().ok().filter(|id| *id > 0 && !f.here)?;
    Some((id, f.name.clone()))
}

/// What the timeline shows now, as something an album can hold. None: everything, or an album.
fn now(s: &State) -> Option<Rule> {
    // (someone without a name yet is only a number that changes: a name first)
    if s.album.is_some() || s.person.is_some_and(|p| p < 0) {
        return None;
    }
    let r = Rule {
        query: s.query.trim().into(),
        kind: s.kind,
        stars: s.stars,
        category: s.category,
        only: s.only.clone(),
        folder: s.filter.clone(),
        only_here: s.only_here && s.filter.is_some(),
        person: s.person,
    };
    (r != Rule::default()).then_some(r)
}

/// "Keep as an album": of what's found now, and later.
fn keep(s: &mut State, ui: &PhotosWindow) {
    let Some(rule) = now(s) else { return };
    if let Some(id) = s.page.changing.take() {
        let name = album_name(s, id);
        let done = Library::open(&library_file()).and_then(|l| l.set_rule(id, &rule));
        ui.set_note(
            match done {
                Ok(()) => tr!("“{}” holds what's found here now", name),
                Err(e) => tr!("That didn't work: {}", e),
            }
            .into(),
        );
        ui.set_note_undo(false);
        return marks_changed(s, ui);
    }
    let mut name = rule.query.clone();
    if let Some(c) = name.chars().next() {
        name = c.to_uppercase().chain(name.chars().skip(1)).collect();
    }
    s.page.keeping = Some(rule);
    s.asked_for.clear();
    ui.set_ask_title(tr!("Keep this as an album").into());
    ui.set_ask_text(tr!("New photos that fit come into it by themselves.").into());
    ui.set_ask_error("".into());
    ui.set_ask_name(name.into());
    ui.set_ask(5);
}

/// Asks for a new album's name, or another for the one at this place.
pub(super) fn ask_name(s: &mut State, ui: &PhotosWindow, i: i32) {
    s.page.keeping = None;
    let this = on_page(s, i);
    s.asked_for = this.iter().map(|t| t.0).collect();
    let within = s.albums.iter().find(|a| a.id == s.page.inside);
    ui.set_ask_title(
        match (&this, within) {
            (Some(_), _) => tr!("Rename this album"),
            (None, Some(a)) => tr!("A new album in “{}”", a.name),
            _ => tr!("A new album"),
        }
        .into(),
    );
    ui.set_ask_text(
        match this {
            Some(_) => String::new(),
            None => tr!("Pick photos for it afterwards. A photo can be in several albums, and stays in its folder."),
        }
        .into(),
    );
    ui.set_ask_error("".into());
    ui.set_ask_name(this.map_or(String::new(), |t| t.1).into());
    ui.set_ask(5);
}

pub(super) fn named(s: &mut State, ui: &PhotosWindow, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return ui.set_ask_error(tr!("Type a name first.").into());
    }
    let this = s.asked_for.first().copied();
    if s.albums
        .iter()
        .any(|a| Some(a.id) != this && a.name.to_lowercase() == name.to_lowercase())
    {
        return ui.set_ask_error(tr!("There's an album called that already.").into());
    }
    let rule = s.page.keeping.clone();
    let inside = if s.view == 1 { s.page.inside } else { 0 };
    let done = Library::open(&library_file()).and_then(|l| match (this, &rule) {
        (Some(id), _) => l.rename_album(id, name),
        (None, rule) => l.batch(|l| {
            let id = l.new_album(name)?;
            if let Some(r) = rule {
                l.set_rule(id, r)?;
            }
            l.set_album_inside(id, inside)
        }),
    });
    match done {
        Ok(()) => {
            s.page.keeping = None;
            ui.invoke_end_ask();
            if rule.is_some() {
                ui.set_note(tr!("“{}” is with your albums", name).into());
                ui.set_note_undo(false);
            }
        }
        Err(e) => ui.set_ask_error(e.to_string().into()),
    }
    marks_changed(s, ui);
}

/// This album and all those inside it, however deep.
fn family(s: &State, id: i64) -> HashSet<i64> {
    let mut all = HashSet::from([id]);
    loop {
        let more: Vec<i64> = s
            .albums
            .iter()
            .filter(|a| all.contains(&a.inside) && !all.contains(&a.id))
            .map(|a| a.id)
            .collect();
        if more.is_empty() {
            return all;
        }
        all.extend(more);
    }
}

/// An album's photos, with those of the albums inside it.
pub(super) fn photos_of(s: &State, id: i64) -> HashSet<i64> {
    let all = family(s, id);
    s.albums
        .iter()
        .filter(|a| all.contains(&a.id))
        .flat_map(|a| a.items.iter().copied())
        .collect()
}

/// The albums it can go into, with what's typed in their name.
pub(super) fn offer(s: &State, ui: &PhotosWindow, typed: &str) {
    let t = typed.trim().to_lowercase();
    let Some(&id) = s.asked_for.first() else {
        return;
    };
    let not = family(s, id);
    let within = s.albums.iter().find(|a| a.id == id).map_or(0, |a| a.inside);
    let mut names: Vec<slint::SharedString> = Vec::new();
    // ("" is the page itself)
    if t.is_empty() && within != 0 {
        names.push("".into());
    }
    let can = |a: &&Album| a.rule.is_none() && a.id != within && !not.contains(&a.id);
    names.extend(
        s.albums
            .iter()
            .filter(can)
            .filter(|a| a.name.to_lowercase().contains(&t))
            .map(|a| slint::SharedString::from(a.name.as_str())),
    );
    very_one_first(&mut names, typed);
    let new = !t.is_empty() && !s.albums.iter().any(|a| a.name.to_lowercase() == t);
    ui.set_ask_new(if new { typed.trim() } else { "" }.into());
    ui.set_ask_folders(ModelRc::new(VecModel::from(names)));
}

fn put_inside(s: &mut State, ui: &PhotosWindow, name: &str) {
    let Some(id) = s.asked_for.first().copied() else {
        return;
    };
    let name = name.trim().to_string();
    let not = family(s, id);
    let there = s.albums.iter().find(|a| a.name == name).map(|a| a.id);
    if there.is_some_and(|t| not.contains(&t)) {
        return;
    }
    let (this, was) = (
        album_name(s, id),
        s.albums.iter().find(|a| a.id == id).map_or(0, |a| a.inside),
    );
    mark(
        s,
        ui,
        |_| match name.as_str() {
            "" => tr!("“{}” is on the Albums page again", this),
            n => tr!("“{}” is in “{}” now", this, n),
        },
        |l| {
            l.batch(|l| {
                let to = match (name.as_str(), there) {
                    ("", _) => 0,
                    (_, Some(t)) => t,
                    (n, None) => l.new_album(n)?,
                };
                l.set_album_inside(id, to)
            })?;
            Ok(Change::AlbumInside(id, was))
        },
    );
    ui.invoke_end_ask();
}

/// The order another computer has them in.
pub(super) fn take_order(s: &mut State, ui: &PhotosWindow, st: &crate::settings::Settings) {
    s.page.order = st.album_order as u8;
    shelves(s);
    tell(s, ui);
}

fn order(s: &mut State, by: u8) {
    s.page.order = by;
    let mut st = crate::settings::load();
    st.album_order = by.into();
    crate::settings::save(&st);
}

/// One place earlier or later (`by` -1 or 1), or to the front (0). The order is your own then.
fn shift(s: &mut State, ui: &PhotosWindow, i: usize, by: i32) {
    // (the first one is the favourites, or the album they're all in)
    let mut ids: Vec<i64> = s
        .shelves
        .iter()
        .skip(1)
        .filter_map(|f| f.prefix.parse().ok())
        .filter(|id| *id > 0)
        .collect();
    let id = s.shelves.get(i).and_then(|f| f.prefix.parse().ok());
    let Some(from) = id.and_then(|id: i64| ids.iter().position(|x| *x == id)) else {
        return;
    };
    let to = match by {
        0 => 0,
        b => from.saturating_add_signed(b as isize).min(ids.len() - 1),
    };
    let id = ids.remove(from);
    ids.insert(to, id);
    if let Err(e) = Library::open(&library_file()).and_then(|l| l.order_albums(&ids)) {
        ui.set_note(tr!("That didn't work: {}", e).into());
        ui.set_note_undo(false);
        return;
    }
    order(s, 2);
    marks_changed(s, ui);
}

/// The photos that fit: the folder, the person, the kind, the stars, and every word.
pub(super) fn fitting<'a>(s: &'a State, r: &Rule) -> Vec<&'a Item> {
    let person = r
        .person
        .map(|p| s.people.iter().find(|x| x.id == p).map(|x| &x.items));
    let words = crate::search::words(&r.query);
    let by_look = content_page::fits(s, &r.query, &words).unwrap_or_default();
    s.all
        .iter()
        .filter(|i| {
            r.folder.as_ref().is_none_or(|(acc, prefix)| {
                everywhere(s, i).any(|c| {
                    &c.account == acc
                        && c.path
                            .strip_prefix(prefix.as_str())
                            .is_some_and(|rest| !(r.only_here && rest.contains('/')))
                })
            })
        })
        .filter(|i| person.is_none_or(|p| p.is_some_and(|p| p.contains(&i.id))))
        .filter(|i| r.kind == 0 || (r.kind == 2) == i.video)
        .filter(|i| {
            let is = |a: &String| everywhere(s, i).any(|c| *a == c.account);
            r.only.as_ref().is_none_or(is)
        })
        .filter(|i| r.stars == 0 || s.marks.stars.get(&i.id).is_some_and(|n| *n >= r.stars))
        .filter(|i| r.category == 0 || marks::category(s, i) == r.category % marks::NONE)
        // (what's not read yet doesn't hide anything: it's looked at again then)
        .filter(|i| {
            words.is_empty()
                || s.texts.is_empty()
                || by_look.contains(&i.id)
                || reading_page::fits(s, i.id, &words)
        })
        .collect()
}

/// Fills the albums that fill themselves.
pub(super) fn fill(s: &mut State) {
    let rules: Vec<(usize, Rule)> = s
        .albums
        .iter()
        .enumerate()
        .filter_map(|(i, a)| Some((i, a.rule.clone()?)))
        .collect();
    let words = |r: &Rule| !crate::search::words(&r.query).is_empty();
    if s.texts.is_empty() && !s.all.is_empty() && rules.iter().any(|r| words(&r.1)) {
        // (it comes back here when they're there)
        find_texts(s);
    }
    for (i, r) in rules {
        if words(&r) {
            content_page::ask(s, &r.query, false);
            if s.texts.is_empty() {
                continue;
            }
        }
        s.albums[i].items = fitting(s, &r).into_iter().map(|i| i.id).collect();
    }
}

/// The page's stacks: the favourites first, then each album. Inside one: all of it first.
pub(super) fn shelves(s: &mut State) {
    if s.view != 1 {
        return;
    }
    fill(s);
    let alive: HashSet<i64> = s.albums.iter().map(|a| a.id).collect();
    if !alive.contains(&s.page.inside) {
        s.page.inside = 0;
    }
    // (looking through every photo for every album would be slow: only through its own)
    let place: HashMap<i64, usize> = s.all.iter().enumerate().map(|(n, i)| (i.id, n)).collect();
    let shelf = |id: i64, name: &str, of: &HashSet<i64>, here: bool| {
        let mut e = FolderEntry {
            account: String::new(),
            prefix: id.to_string(),
            name: name.to_string(),
            photos: 0,
            videos: 0,
            samples: Vec::new(),
            here,
        };
        let mut newest = i64::MIN;
        let mut its: Vec<usize> = of.iter().filter_map(|id| place.get(id).copied()).collect();
        its.sort_unstable();
        for i in its.into_iter().map(|n| &s.all[n]) {
            newest = newest.max(i.when);
            if i.video {
                e.videos += 1;
            } else {
                e.photos += 1;
            }
            if e.samples.len() < 3 {
                e.samples.push(i.id);
            }
        }
        (e, newest)
    };
    let inside = s.page.inside;
    let first = match inside {
        0 => shelf(0, &tr!("Favourites"), &s.hearts, true).0,
        id => shelf(id, &tr!("Everything in it"), &photos_of(s, id), true).0,
    };
    // (nothing of yours, so it's neither renamed nor moved)
    let receipts = Some(s.reading.receipts())
        .filter(|r| inside == 0 && !r.is_empty())
        .map(|r| shelf(ON_RECEIPTS, &album_name(s, ON_RECEIPTS), r, true).0)
        .filter(|r| r.photos > 0);
    let mut all: Vec<_> = s
        .albums
        .iter()
        // (one whose album was deleted is on the page itself)
        .filter(|a| if alive.contains(&a.inside) { a.inside } else { 0 } == inside)
        .map(|a| (shelf(a.id, &a.name, &photos_of(s, a.id), false), a.place))
        .collect();
    // (they come by name)
    match s.page.order {
        1 => all.sort_by_key(|((_, newest), _)| std::cmp::Reverse(*newest)),
        2 => all.sort_by_key(|(_, place)| place.unwrap_or(i64::MAX)),
        _ => {}
    }
    s.shelves = std::iter::once(first)
        .chain(receipts)
        .chain(all.into_iter().map(|((e, _), _)| e))
        .collect();
}

/// One of them was clicked.
pub(super) fn open_shelf(s: &mut State, ui: &PhotosWindow, i: usize) {
    let Some(f) = s.shelves.get(i) else { return };
    let (id, here) = (f.prefix.parse::<i64>().unwrap_or(0), f.here);
    if !here && s.albums.iter().any(|a| a.inside == id) {
        s.page.inside = id;
        shelves(s);
        show(s, ui);
        return ui.invoke_stacks_to(0);
    }
    s.album = Some(id);
    s.person = None;
    s.filter = None;
    from_the_top(s, ui);
}

/// What's under an album's name: how many photos, and what kind of album.
pub(super) fn about(s: &State, f: &FolderEntry) -> String {
    let id = f.prefix.parse::<i64>().unwrap_or(0);
    let count = words::counted(f.photos, f.videos);
    if f.here {
        return count;
    }
    let within = s.albums.iter().filter(|a| a.inside == id).count();
    let fills = s.albums.iter().any(|a| a.id == id && a.rule.is_some());
    let kind = match (within, fills) {
        (0, true) => tr!("FILLS ITSELF"),
        (0, false) => return count,
        (n, _) => tr!("{n} ALBUM" | "{n} ALBUMS" % n),
    };
    if count.is_empty() {
        return kind;
    }
    format!("{kind} · {count}")
}

/// Tells the window about the page.
pub(super) fn tell(s: &State, ui: &PhotosWindow) {
    let a = ui.global::<A>();
    let name = |id: i64| s.albums.iter().find(|a| a.id == id);
    a.set_inside(words::caps(name(s.page.inside).map_or("", |a| a.name.as_str())).into());
    a.set_order(s.page.order.into());
    a.set_fills(ModelRc::new(VecModel::from(
        s.shelves
            .iter()
            .map(|f| {
                f.prefix
                    .parse()
                    .ok()
                    .and_then(name)
                    .is_some_and(|a| a.rule.is_some())
            })
            .collect::<Vec<bool>>(),
    )));
    let can = s.view == 0 && now(s).is_some();
    a.set_can_keep(can);
    a.set_changing(
        s.page
            .changing
            .filter(|_| can)
            .and_then(name)
            .map_or("", |a| a.name.as_str())
            .into(),
    );
}

/// How the window knows the album being looked at.
pub(super) fn number(s: &State) -> i32 {
    match s.album {
        None => -1,
        Some(a) if s.albums.iter().any(|x| x.id == a && x.rule.is_some()) => FILLS_ITSELF,
        Some(a) => a as i32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shelf_counts_its_photos_and_shows_the_newest() {
        let mut s = State::new(None, Default::default());
        s.view = 1;
        s.all = (0..9)
            .rev()
            .map(|id| Item {
                id,
                when: id,
                video: id == 7,
                ..Item::default()
            })
            .collect();
        // (one of them isn't there any more)
        s.albums = vec![Album {
            id: 5,
            name: "Trip".into(),
            items: HashSet::from([1, 2, 6, 7, 8, 99]),
            ..Album::default()
        }];
        shelves(&mut s);
        let trip = s.shelves.last().unwrap();
        assert_eq!(
            (trip.name.as_str(), trip.photos, trip.videos),
            ("Trip", 4, 1)
        );
        assert_eq!(trip.samples, [8, 7, 6]);
    }
}
