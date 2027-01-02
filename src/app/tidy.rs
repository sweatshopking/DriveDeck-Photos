// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! "Tidy up": chores for the whole library, each with its photos in a grid, ticks, and one button.
//! Nothing is done before the button is pressed, and what's done can be undone.

use drivedeck_core::tr;
use std::time::Duration;

use super::*;
use crate::engine::category;

mod find;
mod sorter;

/// As many go at a time: fewer than the OneDrive client takes for an accident.
pub(super) const AT_ONCE: usize = 800;
/// How tall things are in the grid, as ui/tidy.slint draws them.
const HEAD: f32 = 46.0;
const ROW: f32 = 186.0;
const GAP: f32 = 18.0;

/// (the numbers are those in ui/tidy.slint)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Chore {
    /// The page with all of them.
    #[default]
    All = 0,
    Screenshots = 1,
    Documents = 2,
    Duplicates = 3,
    Places = 4,
    Dark = 5,
    Trips = 6,
    /// Quick sort: its months, and what was marked in one of them.
    Sort = 7,
    Marked = 8,
}

impl Chore {
    fn of(n: i32) -> Self {
        use Chore::*;
        [
            Screenshots,
            Documents,
            Duplicates,
            Places,
            Dark,
            Trips,
            Sort,
            Marked,
        ]
        .into_iter()
        .find(|c| *c as i32 == n)
        .unwrap_or_default()
    }

    /// Its photos are ticked, all that are sure. (Documents are for keeping as often as not, and a
    /// photo may be dark on purpose.)
    fn ticks(self) -> bool {
        matches!(self, Self::Screenshots | Self::Places | Self::Marked)
    }

    /// One row of each group is enough to know it by.
    fn one_row(self) -> bool {
        matches!(self, Self::Trips | Self::Sort)
    }

    /// The category it's about.
    fn category(self) -> Option<u8> {
        match self {
            Self::Screenshots => Some(category::SCREENSHOTS),
            Self::Documents => Some(category::DOCUMENTS),
            _ => None,
        }
    }
}

/// What leaves the timeline, without being deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Hidden {
    pub screenshots: bool,
    pub documents: bool,
}

impl Hidden {
    pub fn load() -> Self {
        let st = crate::settings::load();
        Self {
            screenshots: st.hide_screenshots,
            documents: st.hide_documents,
        }
    }

    pub fn has(self, category: u8) -> bool {
        (self.screenshots && category == category::SCREENSHOTS)
            || (self.documents && category == category::DOCUMENTS)
    }
}

/// Why a photo isn't ticked by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    Favourite,
    InAlbum,
    Marked,
    Edited,
    OnlyOnline,
    NotSure,
}

impl Why {
    fn said(self) -> String {
        match self {
            Self::Favourite => tr!("Favourite"),
            Self::InAlbum => tr!("In an album"),
            Self::Marked => tr!("Has stars or tags"),
            Self::Edited => tr!("Edited"),
            Self::OnlyOnline => tr!("Only online"),
            Self::NotSure => tr!("Not sure"),
        }
    }
}

#[derive(Clone)]
struct One {
    id: i64,
    size: u64,
    why: Option<Why>,
}

/// What the words beside a heading do.
#[derive(Clone, PartialEq)]
enum Act {
    Tick,
    /// Makes an album called so; or it's there already.
    Album(String, bool),
    /// A month to sort: how many are left, of how many, and how many are marked.
    Month(i32, usize, usize, usize),
}

struct Group {
    title: String,
    items: Vec<One>,
    act: Act,
    /// Where they'd be: shown on a map before them.
    at: Option<(f64, f64)>,
}

#[derive(Default)]
pub(super) struct Page {
    chore: Chore,
    /// The photos under their headings.
    groups: Vec<Group>,
    ticked: HashSet<i64>,
    chips: Rc<VecModel<Chip>>,
    heads: Rc<VecModel<ChipHead>>,
    /// How far the grid is scrolled, how much of it is seen, and how many go in a row.
    screen: (f32, f32, usize),
    /// Whose pictures are on screen, or nearly.
    pub near: HashSet<i64>,
    /// Where each photo without a place may have been.
    found: HashMap<i64, (f64, f64)>,
    /// The maps drawn so far, by their spot (None: on its way).
    maps: HashMap<(i32, i32), Option<Image>>,
    /// Which photos are too dark, as far as it's known, by what they were then; and how those on
    /// screen would become.
    dark: HashMap<(i64, i64), bool>,
    pairs: HashMap<i64, Image>,
    /// The month being sorted.
    month: i32,
    sorter: sorter::Sorter,
}

/// Goes up when nobody waits any more for what's being looked for.
static LOOK: AtomicU64 = AtomicU64::new(0);

pub(super) fn connect(ui: &PhotosWindow) {
    let t = ui.global::<Tidy>();
    t.on_open(|| {
        with(open);
    });
    t.on_close(|| {
        with(|s, ui| {
            LOOK.fetch_add(1, Ordering::AcqRel);
            let dark = std::mem::take(&mut s.tidy.dark);
            s.tidy = Page {
                dark,
                ..Page::default()
            };
            let t = ui.global::<Tidy>();
            t.set_on(false);
            t.set_sorting(false);
            t.set_sort_photo(Image::default());
            t.set_chore(0);
            t.set_chips(ModelRc::default());
            t.set_heads(ModelRc::default());
        });
    });
    t.on_choose(|n| {
        with(|s, ui| match Chore::of(n) {
            Chore::Duplicates => copies_page::open(s, ui),
            chore => {
                LOOK.fetch_add(1, Ordering::AcqRel);
                s.tidy.chore = chore;
                fill(s, ui, true);
            }
        });
    });
    t.on_hide(|n| {
        with(|s, ui| hide(s, ui, Chore::of(n)));
    });
    t.on_tick(|id| {
        with(|s, ui| {
            let id = i64::from(id);
            if !s.tidy.ticked.remove(&id) {
                s.tidy.ticked.insert(id);
            }
            ticks_changed(s, ui);
        });
    });
    t.on_tick_group(|n| {
        with(|s, ui| {
            let p = &mut s.tidy;
            let Some(g) = usize::try_from(n).ok().and_then(|n| p.groups.get(n)) else {
                return;
            };
            match g.act.clone() {
                Act::Tick => {
                    tick(&mut p.ticked, g.items.iter().map(|o| o.id));
                    ticks_changed(s, ui);
                }
                Act::Album(name, false) => {
                    s.asked_for = g.items.iter().map(|o| o.id).collect();
                    into_album(s, ui, &name);
                    fill(s, ui, false);
                }
                Act::Album(..) => {}
                Act::Month(month, 0, _, 0) => {
                    // (all of it again)
                    let ids: Vec<i64> = g.items.iter().map(|o| o.id).collect();
                    if sorter::note(ui, &ids, None) {
                        sorter::start(s, ui, month);
                    }
                }
                Act::Month(month, 0, ..) => {
                    (p.month, p.chore) = (month, Chore::Marked);
                    fill(s, ui, true);
                }
                Act::Month(month, ..) => sorter::start(s, ui, month),
            }
        });
    });
    t.on_tick_all(|on| {
        with(|s, ui| {
            s.tidy.ticked.clear();
            if on {
                let all = s.tidy.groups.iter().flat_map(|g| &g.items);
                s.tidy.ticked = all.map(|o| o.id).collect();
            }
            ticks_changed(s, ui);
        });
    });
    t.on_look(|id| {
        with(|s, ui| {
            // (of a month or a trip: only that one)
            let id64 = i64::from(id);
            let one = s.tidy.chore.one_row();
            let all = s.tidy.groups.iter();
            let all = all.filter(|g| !one || g.items.iter().any(|o| o.id == id64));
            let lot = all.flat_map(|g| &g.items).map(|o| o.id).collect();
            copies_page::look(s, ui, lot, Some(i64::from(id)));
        });
    });
    t.on_seen(|y, h, cols| {
        // (a moment later: the page may be drawn while the state is in use)
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(|s, ui| {
                s.tidy.screen = (y, h, cols.max(1) as usize);
                show(s, ui);
            });
        });
    });
    t.on_go(|| {
        with(|s, ui| match s.tidy.chore {
            Chore::Places => tell_places(s, ui),
            Chore::Dark => {
                let ids = ticked(s);
                many::ask_about(s, ui, &ids, 1);
            }
            _ => ask_delete(s, ui),
        });
    });
    t.on_sort(|bin| {
        with(|s, ui| sorter::choose(s, ui, bin));
    });
    t.on_sort_back(|| {
        with(sorter::back);
    });
    t.on_sort_stop(|| {
        with(sorter::stop);
    });
}

/// The ticked ones, in the order of the page.
fn ticked(s: &State) -> Vec<i64> {
    let all = s.tidy.groups.iter().flat_map(|g| &g.items).map(|o| o.id);
    all.filter(|i| s.tidy.ticked.contains(i)).collect()
}

/// (What's marked in Quick sort stays as it's ticked here, also when nothing is deleted now.)
fn ticks_changed(s: &mut State, ui: &PhotosWindow) {
    if s.tidy.chore == Chore::Marked {
        let all = s.tidy.groups.iter().flat_map(|g| &g.items).map(|o| o.id);
        let (on, off): (Vec<i64>, Vec<i64>) = all.partition(|i| s.tidy.ticked.contains(i));
        let _ = sorter::note(ui, &on, Some(true)) && sorter::note(ui, &off, Some(false));
    }
    show(s, ui);
}

pub(super) fn open(s: &mut State, ui: &PhotosWindow) {
    if s.private.open {
        ui.set_note(tr!("Close the private place first.").into());
        return ui.set_note_undo(false);
    }
    s.tidy.chore = Chore::All;
    ui.global::<Tidy>().set_on(true);
    fill(s, ui, true);
}

/// Ticks all of them, or none if they all were.
fn tick(ticked: &mut HashSet<i64>, these: impl Iterator<Item = i64> + Clone) {
    if these.clone().all(|i| ticked.contains(&i)) {
        these.for_each(|i| {
            ticked.remove(&i);
        });
    } else {
        ticked.extend(these);
    }
}

fn hide(s: &mut State, ui: &PhotosWindow, chore: Chore) {
    let mut st = crate::settings::load();
    match chore {
        Chore::Screenshots => st.hide_screenshots = !st.hide_screenshots,
        Chore::Documents => st.hide_documents = !st.hide_documents,
        _ => return,
    }
    crate::settings::save(&st);
    s.hidden = Hidden {
        screenshots: st.hide_screenshots,
        documents: st.hide_documents,
    };
    apply_filter(s);
    s.scroll = s.scroll.min(most_scroll(s, ui));
    ui.set_content_height(s.layout.height + 140.0);
    ui.set_scroll_y(-s.scroll);
    super::show(s, ui);
    fill(s, ui, false);
}

/// Is this in the timeline? What's asked for by name, category, folder, or album always is.
pub(super) fn in_timeline(s: &State, i: &Item) -> bool {
    let asked = s.items_of.is_some()
        || s.album.is_some()
        || s.person.is_some()
        || s.filter.is_some()
        || s.category > 0
        || s.stars > 0
        || !s.query.trim().is_empty();
    asked || s.hearts.contains(&i.id) || !s.hidden.has(marks::category(s, i))
}

/// The library was read again: what's gone leaves the page, and what was ticked stays so.
pub(super) fn refresh(s: &mut State, ui: &PhotosWindow) {
    let t = ui.global::<Tidy>();
    if t.get_sorting() {
        sorter::see(s, ui);
    } else if t.get_on() {
        fill(s, ui, false);
    }
}

/// Looks up what the page is about. `anew`: with the ticks it comes with.
fn fill(s: &mut State, ui: &PhotosWindow, anew: bool) {
    let t = ui.global::<Tidy>();
    let chore = s.tidy.chore;
    t.set_chore(chore as i32);
    if chore == Chore::All {
        s.tidy.groups.clear();
        s.tidy.near.clear();
        t.set_cards(ModelRc::new(VecModel::from(cards(s))));
        return;
    }
    let known: HashSet<i64> = match anew {
        true => HashSet::new(),
        false => (s.tidy.groups.iter().flat_map(|g| &g.items))
            .map(|o| o.id)
            .collect(),
    };
    let groups = match chore {
        Chore::Places => without_place(s),
        Chore::Dark => {
            if anew {
                look_for_dark(s, ui);
            }
            dark(s)
        }
        Chore::Trips => trips(s),
        Chore::Sort => to_sort(s),
        Chore::Marked => marked_ones(s, &known),
        _ => of_category(s),
    };
    let p = &mut s.tidy;
    if anew {
        p.ticked.clear();
        p.screen.0 = 0.0;
    }
    let all: HashSet<i64> = groups.iter().flat_map(|g| &g.items).map(|o| o.id).collect();
    p.ticked.retain(|i| all.contains(i));
    let now = groups.iter().flat_map(|g| &g.items);
    if chore.ticks() && anew {
        p.ticked
            .extend(now.filter(|o| o.why.is_none()).map(|o| o.id));
    } else if chore.ticks() {
        // (one that came later waits for you: nobody has seen it. And one that became a favourite, or
        // went into an album, since it was ticked is yours to decide, like the others of that kind)
        let was = p.groups.iter().flat_map(|g| &g.items);
        let free: HashSet<i64> = was.filter(|o| o.why.is_none()).map(|o| o.id).collect();
        for o in now.filter(|o| o.why.is_some() && free.contains(&o.id)) {
            p.ticked.remove(&o.id);
        }
    }
    p.groups = groups;
    t.set_hides(match chore {
        Chore::Documents => s.hidden.documents,
        _ => s.hidden.screenshots,
    });
    t.set_can_hide(chore.category().is_some());
    t.set_can_tick(!chore.one_row());
    let (title, says, empty) = words_of(s);
    t.set_title(title.into());
    t.set_says(says.into());
    t.set_empty(empty.into());
    t.set_all_n(all.len() as i32);
    t.set_chips(s.tidy.chips.clone().into());
    t.set_heads(s.tidy.heads.clone().into());
    show(s, ui);
}

/// The page's heading, what's said under it, and what it says when there's nothing.
fn words_of(s: &State) -> (String, String, String) {
    match s.tidy.chore {
        Chore::Screenshots => (
            tr!("Screenshots"),
            tr!(
                "Untick the ones to keep, then delete the rest in one go. Favourites, edited ones, ones in albums, and ones Photos isn't sure about are left for you to decide."
            ),
            tr!("No screenshots"),
        ),
        Chore::Documents => (
            tr!("Documents"),
            tr!(
                "Tick what may go. Receipts, letters, and notes can be worth keeping, so nothing is ticked for you."
            ),
            tr!("No documents"),
        ),
        Chore::Places => (
            tr!("Missing places"),
            tr!(
                "These don't say where they were taken, but photos from just before or after do. Look at the map, untick what's wrong, then add the places. Those it can only guess aren't ticked."
            ),
            tr!("Nothing to fill in"),
        ),
        Chore::Dark => (
            tr!("Dark photos"),
            tr!(
                "On the left as it is, on the right as it would become. Tick the ones to improve: some are dark on purpose."
            ),
            tr!("No dark photos"),
        ),
        Chore::Trips => (
            tr!("Trips"),
            tr!(
                "Days in a row away from home, found by where your photos were taken. One press makes an album of each."
            ),
            tr!("No trips found"),
        ),
        Chore::Sort => (
            tr!("Quick sort"),
            tr!(
                "Go through a month photo by photo: the right arrow keeps it, the left one marks it for the bin. Stop whenever you like. Nothing is deleted until you've seen what's marked and press the button."
            ),
            tr!("No photos"),
        ),
        Chore::Marked => (
            words::month_year(
                s.tidy.month.rem_euclid(12) as u32,
                s.tidy.month.div_euclid(12),
            ),
            tr!(
                "This is what you marked. Untick the ones to keep after all, then delete the rest."
            ),
            tr!("Nothing is marked"),
        ),
        Chore::All | Chore::Duplicates => Default::default(),
    }
}

/// What keeps a photo from being ticked by itself.
struct Marks {
    edited: HashSet<i64>,
    albums: HashSet<i64>,
}

impl Marks {
    fn of(s: &State) -> Self {
        let albums = s.albums.iter().filter(|a| a.rule.is_none());
        Marks {
            edited: Library::open(&library_file())
                .and_then(|l| l.edited())
                .unwrap_or_default(),
            albums: albums.flat_map(|a| a.items.iter().copied()).collect(),
        }
    }

    fn why(&self, s: &State, i: &Item) -> Option<Why> {
        let marked = s.marks.stars.contains_key(&i.id)
            || s.marks.tags.get(&i.id).is_some_and(|t| !t.is_empty());
        [
            (s.hearts.contains(&i.id), Why::Favourite),
            (self.albums.contains(&i.id), Why::InAlbum),
            (marked, Why::Marked),
            (self.edited.contains(&i.id), Why::Edited),
        ]
        .into_iter()
        .find_map(|(is, why)| is.then_some(why))
    }
}

fn one(i: &Item, why: Option<Why>) -> One {
    One {
        id: i.id,
        size: i.size,
        why,
    }
}

/// Month by month, the newest first.
fn by_month<'a>(all: impl Iterator<Item = (&'a Item, Option<Why>)>) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut last = None;
    for (i, why) in all {
        let k = month_key(i.when);
        if last != Some(k) {
            last = Some(k);
            out.push(Group {
                title: words::month_year(k.rem_euclid(12) as u32, k.div_euclid(12)),
                items: Vec::new(),
                act: Act::Tick,
                at: None,
            });
        }
        if let Some(g) = out.last_mut() {
            g.items.push(one(i, why));
        }
    }
    out
}

fn of_category(s: &State) -> Vec<Group> {
    let (of, marks) = (s.tidy.chore.category(), Marks::of(s));
    let those = s.all.iter().filter(|i| Some(marks::category(s, i)) == of);
    by_month(those.map(|i| {
        let sure = s.marks.kinds.contains_key(&i.id) || category::is_screenshot(&i.path);
        let why = marks.why(s, i).or((!sure).then_some(Why::NotSure));
        (i, why)
    }))
}

/// Those a camera took at a known time, without a place.
fn places_of(s: &State) -> Vec<(i64, (f64, f64), bool)> {
    let taken = |i: &&Item| i.dated && !i.only_day && i.model.is_some() && !i.video;
    let all: Vec<_> = (s.all.iter().filter(taken))
        .map(|i| (i.id, i.when, s.placed.get(&i.id).map(|p| p.0)))
        .collect();
    find::places(&all)
}

/// Those without a place that one can be found for: together where they'd be together.
fn without_place(s: &mut State) -> Vec<Group> {
    let found: HashMap<i64, ((f64, f64), bool)> = (places_of(s).into_iter())
        .map(|(id, at, sure)| (id, (at, sure)))
        .collect();
    let bits = |at: (f64, f64)| (at.0.to_bits(), at.1.to_bits());
    let towns: HashMap<(u64, u64), &String> =
        s.placed.values().map(|p| (bits(p.0), &p.1)).collect();
    let town = |at: (f64, f64)| {
        towns
            .get(&bits(at))
            .map_or(String::new(), |t| t.to_string())
    };
    let mut out: Vec<(NaiveDate, NaiveDate, Group)> = Vec::new();
    for i in &s.all {
        let Some((at, sure)) = found.get(&i.id).copied() else {
            continue;
        };
        let why = match (sure, i.online) {
            (false, _) => Some(Why::NotSure),
            (_, true) => Some(Why::OnlyOnline),
            _ => None,
        };
        let day = local_time(i.when).date_naive();
        let same = out.last_mut().filter(|(first, _, g)| {
            let near = g.at.is_some_and(|a| crate::places::km(a, at) < 2.0);
            near && (*first - day).num_days() <= 1
        });
        if let Some((first, _, g)) = same {
            *first = day;
            g.items.push(one(i, why));
            continue;
        }
        let group = Group {
            title: town(at),
            items: vec![one(i, why)],
            act: Act::Tick,
            at: Some(at),
        };
        out.push((day, day, group));
    }
    s.tidy.found = found.into_iter().map(|(id, f)| (id, f.0)).collect();
    out.into_iter()
        .map(|(a, b, mut g)| {
            let when = words::span(&a, &b);
            g.title = match g.title.is_empty() {
                true => when,
                false => format!("{} · {when}", g.title),
            };
            g
        })
        .collect()
}

fn tell_places(s: &mut State, ui: &PhotosWindow) {
    let at: Vec<(i64, (f64, f64))> = (ticked(s).into_iter())
        .filter_map(|i| Some((i, *s.tidy.found.get(&i)?)))
        .collect();
    if !at.is_empty() && !still_busy(ui) {
        fill_places(s, ui, at);
    }
}

/// May this one be too dark to be right? (A file that's here, that Photos can edit, and that's a photo.)
fn may_be_dark(s: &State, i: &Item) -> bool {
    !i.video
        && !i.online
        && many::can(&i.path)
        && !crate::engine::file_types::is_raw(std::path::Path::new(&i.path))
        && !matches!(
            marks::category(s, i),
            category::SCREENSHOTS | category::DOCUMENTS
        )
}

fn dark(s: &State) -> Vec<Group> {
    let is = |i: &&Item| s.tidy.dark.get(&(i.id, i.modified)) == Some(&true);
    let marks = Marks::of(s);
    let those = s.all.iter().filter(is).filter(|i| may_be_dark(s, i));
    by_month(those.map(|i| {
        let edited = marks.edited.contains(&i.id);
        (i, edited.then_some(Why::Edited))
    }))
}

/// Looks at the small pictures of those it doesn't know yet, and shows what it finds as it goes.
fn look_for_dark(s: &State, ui: &PhotosWindow) {
    let run = LOOK.fetch_add(1, Ordering::AcqRel) + 1;
    let todo: Vec<(i64, i64, PathBuf)> = (s.all.iter())
        .filter(|i| !s.tidy.dark.contains_key(&(i.id, i.modified)) && may_be_dark(s, i))
        .filter_map(|i| Some((i.id, i.modified, s.roots.get(&i.account)?.join(&i.path))))
        .collect();
    let t = ui.global::<Tidy>();
    t.set_looking("".into());
    if todo.is_empty() {
        return;
    }
    t.set_looking(tr!("Looking through your photos…").into());
    std::thread::spawn(move || {
        let on = || LOOK.load(Ordering::Acquire) == run && !CLOSED.load(Ordering::Acquire);
        let most = std::thread::available_parallelism().map_or(1, |n| (n.get() / 4).clamp(1, 3));
        let (next, done) = (
            std::sync::atomic::AtomicUsize::new(0),
            Mutex::new(Vec::new()),
        );
        let (todo, next, done, on) = (&todo, &next, &done, &on);
        let tell = |last: bool| {
            let some = std::mem::take(&mut *done.lock().unwrap_or_else(|e| e.into_inner()));
            let far = next.load(Ordering::Relaxed).min(todo.len()) * 100 / todo.len();
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| {
                    s.tidy.dark.extend(some);
                    if LOOK.load(Ordering::Acquire) != run || s.tidy.chore != Chore::Dark {
                        return;
                    }
                    let line = match last {
                        true => String::new(),
                        false => tr!("Looking through your photos… {}%", far),
                    };
                    ui.global::<Tidy>().set_looking(line.into());
                    fill(s, ui, false);
                });
            });
        };
        std::thread::scope(|scope| {
            let all: Vec<_> = (0..most)
                .map(|_| {
                    scope.spawn(move || {
                        let th = Thumbnailer::build(&thumbs::cache_dir());
                        while let Some((id, at, file)) =
                            todo.get(next.fetch_add(1, Ordering::Relaxed))
                        {
                            if !on() {
                                return;
                            }
                            let small = carefully(|| thumbs::large(&th, file)).ok().flatten();
                            // (one that can't be read now is looked at again another time)
                            if let Some(img) = small.and_then(|f| image::open(f).ok()) {
                                let is = find::is_dark(&img.into_rgba8());
                                let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
                                done.push(((*id, *at), is));
                            }
                        }
                    })
                })
                .collect();
            let mut last = std::time::Instant::now();
            while !all.iter().all(|h| h.is_finished()) {
                std::thread::sleep(Duration::from_millis(100));
                if last.elapsed() > Duration::from_millis(1500) && on() {
                    last = std::time::Instant::now();
                    tell(false);
                }
            }
        });
        tell(true);
    });
}

fn trips(s: &State) -> Vec<Group> {
    let of: HashMap<i64, &Item> = s.all.iter().map(|i| (i.id, i)).collect();
    (MadeFrom::new(s).trips().into_iter())
        .filter_map(|m| {
            let What::Trip(place, a, b) = &m.what else {
                return None;
            };
            let name = format!("{place}, {}", words::span(a, b));
            let low = name.to_lowercase();
            let album = s.albums.iter().find(|x| x.name.to_lowercase() == low);
            let there = album.is_some_and(|x| m.items.iter().all(|i| x.items.contains(i)));
            Some(Group {
                title: format!(
                    "{place} · {} · {}",
                    words::span(a, b),
                    words::photos(m.items.len())
                ),
                items: (m.items.iter())
                    .filter_map(|i| Some(one(of.get(i)?, None)))
                    .collect(),
                act: Act::Album(name, there),
                at: None,
            })
        })
        .collect()
}

/// The months, and how far each is sorted. (A RAW goes with its JPEG.)
fn to_sort(s: &State) -> Vec<Group> {
    let sorted = sorter::sorted();
    let raws: HashSet<i64> = crate::together::raws(&s.all).into_values().collect();
    let those = s.all.iter().filter(|i| !raws.contains(&i.id));
    let keys: HashMap<i64, i32> = s.all.iter().map(|i| (i.id, month_key(i.when))).collect();
    let mut out = by_month(those.map(|i| (i, None)));
    for g in &mut out {
        let left = g.items.iter().filter(|o| !sorted.contains_key(&o.id));
        let bin = g.items.iter().filter(|o| sorted.get(&o.id) == Some(&true));
        let (left, bin, of) = (left.count(), bin.count(), g.items.len());
        g.act = Act::Month(keys[&g.items[0].id], left, of, bin);
        let more = match left {
            0 => tr!("all sorted"),
            l if l == of => words::photos(of),
            l => tr!("{} of {} left", words::grouped(l), words::grouped(of)),
        };
        g.title = format!("{} · {more}", g.title);
    }
    out
}

/// How many of a month are marked.
fn marked(s: &State, sorted: &HashMap<i64, bool>, month: i32) -> usize {
    let of = s.all.iter().filter(|i| month_key(i.when) == month);
    of.filter(|i| sorted.get(&i.id) == Some(&true)).count()
}

/// What's marked in the month, and what was until it was unticked just now.
fn marked_ones(s: &State, known: &HashSet<i64>) -> Vec<Group> {
    let (sorted, marks) = (sorter::sorted(), Marks::of(s));
    let of = s.all.iter().filter(|i| month_key(i.when) == s.tidy.month);
    let of = of.filter(|i| sorted.get(&i.id) == Some(&true) || known.contains(&i.id));
    let mut out = by_month(of.map(|i| (i, marks.why(s, i))));
    // (it's the page's heading already)
    out.iter_mut()
        .for_each(|g| g.title = words::photos(g.items.len()));
    out
}

fn cards(s: &State) -> Vec<Chorecard> {
    let count = |c: Chore| {
        let of = c.category();
        s.all
            .iter()
            .filter(|i| Some(marks::category(s, i)) == of)
            .count()
    };
    let said = |n: usize| match n {
        0 => tr!("None"),
        n => words::grouped(n),
    };
    let card = |chore: Chore, title: String, detail: String, count: String, hides: i32| Chorecard {
        id: chore as i32,
        title: title.into(),
        detail: detail.into(),
        count: count.into(),
        hides,
    };
    vec![
        card(
            Chore::Screenshots,
            tr!("Screenshots"),
            tr!(
                "Delete them in one go: untick the ones to keep. Or leave them out of the timeline."
            ),
            said(count(Chore::Screenshots)),
            s.hidden.screenshots.into(),
        ),
        card(
            Chore::Documents,
            tr!("Documents"),
            tr!(
                "Receipts, letters, and notes among your photos. They can stay out of the timeline and still be found."
            ),
            said(count(Chore::Documents)),
            s.hidden.documents.into(),
        ),
        card(
            Chore::Duplicates,
            tr!("Duplicates"),
            tr!("Photos that are here twice. Nothing is deleted until you say so"),
            String::new(),
            -1,
        ),
        card(
            Chore::Sort,
            tr!("Quick sort"),
            tr!(
                "Keep or bin, photo by photo with two keys, a month at a time. Stop whenever you like."
            ),
            String::new(),
            -1,
        ),
        card(
            Chore::Places,
            tr!("Missing places"),
            tr!("Photos that don't say where they were taken get the place of those around them."),
            said(places_of(s).len()),
            -1,
        ),
        card(
            Chore::Dark,
            tr!("Dark photos"),
            tr!("Brighten many in one go, and see first what becomes of them."),
            String::new(),
            -1,
        ),
        card(
            Chore::Trips,
            tr!("Trips"),
            tr!("Make an album of a trip with one press."),
            String::new(),
            -1,
        ),
    ]
}

/// Where each photo is: what's over it, and its place under that. Says how tall it all is.
fn places(groups: &[usize], cols: usize) -> (Vec<f32>, f32) {
    let mut y = 0.0;
    let tops = groups
        .iter()
        .map(|n| {
            let top = y;
            y += HEAD + n.div_ceil(cols.max(1)) as f32 * ROW + GAP;
            top
        })
        .collect();
    (tops, y)
}

/// The same rows: only what changed is set, so nothing flickers.
fn put<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    while model.row_count() > rows.len() {
        model.remove(rows.len());
    }
    for (n, row) in rows.into_iter().enumerate() {
        match model.row_data(n) {
            Some(had) if had == row => {}
            Some(_) => model.set_row_data(n, row),
            None => model.push(row),
        }
    }
}

/// Puts what's on screen, or nearly, on the page; its pictures are asked for and come later.
pub(super) fn show(s: &mut State, ui: &PhotosWindow) {
    let t = ui.global::<Tidy>();
    if t.get_sorting() {
        return sorter::came(s, ui);
    }
    if !t.get_on() || s.tidy.chore == Chore::All {
        return;
    }
    let (y, h, cols) = s.tidy.screen;
    let cols = cols.max(1);
    let p = &mut s.tidy;
    // (a map takes the first place)
    let cells = |g: &Group| match p.chore.one_row() {
        true => g.items.len().min(cols),
        false => g.items.len() + usize::from(g.at.is_some()),
    };
    let lens: Vec<usize> = p.groups.iter().map(cells).collect();
    let (tops, tall) = places(&lens, cols);
    let (from, to) = (y - h, y + 2.0 * h);
    let (mut chips, mut heads) = (Vec::new(), Vec::new());
    let mut near = HashSet::new();
    let mut wanted = HashSet::new();
    let mut maps = Vec::new();
    for (n, (g, top)) in p.groups.iter().zip(&tops).enumerate() {
        let end = tops.get(n + 1).copied().unwrap_or(tall);
        if end < from || *top > to {
            continue;
        }
        let of = &g.items;
        let (act, off) = match &g.act {
            Act::Tick if of.iter().all(|o| p.ticked.contains(&o.id)) => (tr!("Untick all"), false),
            Act::Tick => (tr!("Tick all"), false),
            Act::Album(_, true) => (tr!("In your albums"), true),
            Act::Album(..) => (tr!("Make an album"), false),
            Act::Month(_, 0, _, 0) => (tr!("Sort again"), false),
            Act::Month(_, 0, _, n) => {
                (tr!("See the {n} marked" | "See the {n} marked" % *n), false)
            }
            Act::Month(_, left, all, _) if left == all => (tr!("Start"), false),
            Act::Month(..) => (tr!("Go on"), false),
        };
        heads.push(ChipHead {
            n: n as i32,
            y: *top,
            title: g.title.as_str().into(),
            act: act.into(),
            off,
        });
        let mut first = 0;
        if let Some(at) = g.at {
            first = 1;
            let spot = crate::places::spot(at.0, at.1);
            let img = p.maps.get(&spot).cloned();
            if img.is_none() {
                maps.push((spot, at));
            }
            let img = img.flatten();
            chips.push(Chip {
                id: -1 - n as i32,
                col: 0,
                y: top + HEAD,
                loaded: img.is_some(),
                img: img.unwrap_or_default(),
                map: true,
                ..Chip::default()
            });
        }
        for (k, one) in of.iter().enumerate().take(lens[n] - first) {
            let k = k + first;
            let at = top + HEAD + (k / cols) as f32 * ROW;
            if at + ROW < from || at > to {
                continue;
            }
            near.insert(one.id);
            let mut img = s.images.get(&one.id).cloned();
            if img.is_none() && !s.asked.contains(&one.id) {
                wanted.insert(one.id);
            }
            if p.chore == Chore::Dark
                && let Some(small) = &img
            {
                let pair = p.pairs.entry(one.id).or_insert_with(|| pair(small));
                img = Some(pair.clone());
            }
            chips.push(Chip {
                id: one.id as i32,
                col: (k % cols) as i32,
                y: at,
                loaded: img.is_some(),
                img: img.unwrap_or_default(),
                on: p.ticked.contains(&one.id),
                why: one.why.map(Why::said).unwrap_or_default().into(),
                ..Chip::default()
            });
        }
    }
    p.pairs.retain(|i, _| near.contains(i));
    put(&p.chips, chips);
    put(&p.heads, heads);
    let all = p.groups.iter().flat_map(|g| &g.items);
    let (n, room) = all
        .filter(|o| p.ticked.contains(&o.id))
        .fold((0, 0), |(n, room), o| (n + 1, room + o.size));
    t.set_ticked(n);
    let n = n as usize;
    let (line, go, danger) = match p.chore {
        Chore::Places => (
            tr!("{n} ticked" | "{n} ticked" % n),
            tr!("Add the places"),
            false,
        ),
        Chore::Dark => (tr!("{n} ticked" | "{n} ticked" % n), tr!("Improve…"), false),
        _ => (
            format!(
                "{} · {}",
                tr!("{n} ticked" | "{n} ticked" % n),
                how_big(room)
            ),
            tr!("Delete it…" | "Delete these {n}…" % n),
            true,
        ),
    };
    t.set_line(line.into());
    t.set_go_text(go.into());
    t.set_danger(danger);
    t.set_tall(tall);
    p.near = near;
    draw_maps(s, maps);
    let files: Vec<(i64, PathBuf)> = (s.all.iter())
        .filter(|i| wanted.contains(&i.id))
        .filter_map(|i| Some((i.id, s.roots.get(&i.account)?.join(&i.path))))
        .collect();
    want(s, files);
}

/// Asks for small pictures, the first ones first.
fn want(s: &mut State, files: Vec<(i64, PathBuf)>) {
    if files.is_empty() {
        return;
    }
    let (q, cv) = &*s.queue;
    let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
    // (the last in line is made first)
    for w in files.into_iter().rev() {
        if s.asked.insert(w.0) {
            q.push(w);
        }
    }
    cv.notify_all();
}

/// As big as they're drawn on a sharp screen.
const PAIR: (u32, u32) = (400, 352);

fn pair(small: &Image) -> Image {
    let Some(p) = small.to_rgba8() else {
        return small.clone();
    };
    let Some(img) = RgbaImage::from_raw(p.width(), p.height(), p.as_bytes().to_vec()) else {
        return small.clone();
    };
    let both = find::before_and_after(&img, PAIR.0, PAIR.1);
    Image::from_rgba8(SharedPixelBuffer::clone_from_slice(
        both.as_raw(),
        PAIR.0,
        PAIR.1,
    ))
}

/// Draws the app's own map around each place: nobody is asked for anything.
fn draw_maps(s: &mut State, of: Vec<((i32, i32), (f64, f64))>) {
    if of.is_empty() {
        return;
    }
    s.tidy.maps.extend(of.iter().map(|m| (m.0, None)));
    std::thread::spawn(move || {
        for (spot, (lat, lon)) in of {
            let view = crate::world::View {
                lat,
                lon,
                km: 300.0,
                across: 0.0,
                w: PAIR.0,
                h: PAIR.1,
            };
            let Some(m) = crate::world::render(view) else {
                continue;
            };
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                m.as_raw(),
                m.width(),
                m.height(),
            );
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| {
                    s.tidy.maps.insert(spot, Some(Image::from_rgba8(buf)));
                    show(s, ui);
                });
            });
        }
    });
}

/// What goes at a time, in the order of the page. (Of a Live Photo there are two files.)
fn first_of(ids: impl Iterator<Item = i64>, files: impl Fn(i64) -> usize) -> Vec<i64> {
    let mut n = 0;
    ids.take_while(|id| {
        n += files(*id);
        n <= AT_ONCE
    })
    .collect()
}

fn ask_delete(s: &mut State, ui: &PhotosWindow) {
    let all = ticked(s);
    let raws = crate::together::raws(&s.all);
    let files = |id| {
        let twins = s.doubles.get(&id).map_or(0, |d| d.len());
        1 + twins + usize::from(s.live.contains_key(&id)) + usize::from(raws.contains_key(&id))
    };
    let ids = first_of(all.iter().copied(), files);
    if ids.is_empty() || ui.get_busy() {
        return;
    }
    // (the camera's RAW goes with its JPEG, or it would come up in its place)
    let with: HashSet<i64> = ids.iter().copied().collect();
    let more = ids.iter().filter_map(|i| raws.get(i).copied());
    let more: Vec<i64> = more.filter(|r| !with.contains(r)).collect();
    let both: Vec<i64> = ids.iter().chain(&more).copied().collect();
    let mut text = where_deleted_go(s, &those(&s.all, &both));
    if !more.is_empty() {
        text.push(' ');
        text.push_str(&tr!("Their RAW files go too."));
    }
    if all.len() > ids.len() {
        text.push_str(&tr!(" That's as many as go at a time, because OneDrive stops when too many files are gone at once. The others stay ticked."));
    }
    let n = ids.len();
    ui.set_ask_title(
        match (s.tidy.chore, n) {
            (Chore::Screenshots, 1) => tr!("Delete this screenshot?"),
            (Chore::Screenshots, _) => {
                tr!("Delete this {n} screenshot?" | "Delete these {n} screenshots?" % n)
            }
            (_, 1) => tr!("Delete this photo?"),
            _ => tr!("Delete this {n} photo?" | "Delete these {n} photos?" % n),
        }
        .into(),
    );
    ui.set_ask_text(text.into());
    ui.set_ask_error("".into());
    ui.set_ask_name("".into());
    s.copies.asking = false;
    s.asked_for = both;
    ui.set_ask(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// January 2027, day by day back; all of these are screenshots by their name, but for `like`.
    fn state() -> State {
        let mut s = State::new(None, Default::default());
        let month = 31 * 24 * 3600;
        let start = 1_800_000_000;
        let item = |id: i64, path: &str, when| Item {
            id,
            account: "a".into(),
            path: path.into(),
            size: 1000,
            when,
            ..Item::default()
        };
        s.all = vec![
            item(1, "Screenshot 1.png", start),
            item(2, "Screenshots/2.png", start - 60),
            item(3, "beach.jpg", start - 120),
            item(4, "Screenshot 4.png", start - month),
            item(5, "looks-like-one.png", start - month - 60),
            item(6, "Screenshot 6.png", start - month - 120),
            item(7, "letter.jpg", start - month - 180),
            item(8, "Screenshot 8.png", start - month - 240),
            item(9, "Screenshot 9.png", start - month - 300),
        ];
        s.hearts = HashSet::from([4]);
        s.marks.like = HashMap::from([(5, category::SCREENSHOTS), (7, category::DOCUMENTS)]);
        s.marks.tags = HashMap::from([(8, vec!["tickets".to_string()])]);
        s.albums = vec![Album {
            id: 5,
            items: HashSet::from([6]),
            ..Album::default()
        }];
        s
    }

    fn sorted(of: &HashSet<i64>) -> Vec<i64> {
        let mut v: Vec<i64> = of.iter().copied().collect();
        v.sort_unstable();
        v
    }

    fn with_window(s: State) -> PhotosWindow {
        let ui = pretend::window(false);
        connect(&ui);
        STATE.set(Some(s));
        ui
    }

    #[test]
    fn what_matters_to_you_is_not_ticked() {
        let ui = with_window(state());
        with(open);
        let t = ui.global::<Tidy>();
        assert_eq!(t.get_cards().row_data(0).unwrap().count, "7");
        assert_eq!(t.get_cards().row_data(1).unwrap().count, "1");
        t.invoke_choose(Chore::Screenshots as i32);
        t.invoke_seen(0.0, 2000.0, 4);
        pretend::turn();
        with(|s, _| {
            assert_eq!(sorted(&s.tidy.ticked), [1, 2, 9]);
            let why: Vec<_> = s
                .tidy
                .groups
                .iter()
                .flat_map(|g| &g.items)
                .map(|o| (o.id, o.why))
                .collect();
            assert!(
                why.contains(&(4, Some(Why::Favourite))) && why.contains(&(5, Some(Why::NotSure)))
            );
            assert!(
                why.contains(&(6, Some(Why::InAlbum))) && why.contains(&(8, Some(Why::Marked)))
            );
        });
        assert_eq!((t.get_ticked(), t.get_all_n()), (3, 7));
        assert_eq!(
            (t.get_heads().row_count(), t.get_chips().row_count()),
            (2, 7)
        );
        // documents: nothing is
        t.invoke_choose(Chore::Documents as i32);
        with(|s, _| assert!(s.tidy.ticked.is_empty() && s.tidy.groups.len() == 1));
    }

    #[test]
    fn only_what_is_ticked_is_asked_about() {
        let ui = with_window(state());
        with(open);
        let t = ui.global::<Tidy>();
        t.invoke_choose(Chore::Screenshots as i32);
        t.invoke_tick(2);
        t.invoke_tick(5);
        t.invoke_go();
        with(|s, _| assert_eq!(s.asked_for, [1, 5, 9]));
        assert_eq!(ui.get_ask(), 1, "asked first");
        ui.set_ask(0);
        // gone from the library meanwhile, and one that's new, which nobody has seen: your ticks stay
        with(|s, ui| {
            s.all.retain(|i| i.id != 9);
            let new = Item {
                id: 10,
                path: "Screenshot 10.png".into(),
                ..s.all[0].clone()
            };
            s.all.insert(0, new);
            refresh(s, ui);
            assert_eq!(sorted(&s.tidy.ticked), [1, 5]);
            assert!(
                s.tidy
                    .groups
                    .iter()
                    .flat_map(|g| &g.items)
                    .any(|o| o.id == 10)
            );
            // a favourite since: left for you. Ticked all the same: that counts
            s.hearts.insert(1);
            refresh(s, ui);
            assert_eq!(sorted(&s.tidy.ticked), [5]);
            s.tidy.ticked.insert(1);
            refresh(s, ui);
            assert_eq!(sorted(&s.tidy.ticked), [1, 5]);
            s.hearts.remove(&1);
        });
        t.invoke_tick_all(false);
        t.invoke_go();
        assert_eq!(ui.get_ask(), 0, "nothing ticked: nothing asked");
        // a whole month on, then off
        t.invoke_tick_group(1);
        with(|s, _| assert_eq!(sorted(&s.tidy.ticked), [4, 5, 6, 8]));
        t.invoke_tick_group(1);
        with(|s, _| assert!(s.tidy.ticked.is_empty()));
        // another chore, or back: no ticks are left over
        t.invoke_tick_all(true);
        t.invoke_choose(0);
        t.invoke_choose(Chore::Documents as i32);
        with(|s, _| assert!(s.tidy.ticked.is_empty()));
    }

    #[test]
    fn hidden_ones_leave_the_timeline_only() {
        let mut s = state();
        let ids = |s: &mut State| {
            apply_filter(s);
            s.items.iter().map(|i| i.id).collect::<Vec<_>>()
        };
        s.stacks.on = false;
        assert_eq!(ids(&mut s).len(), 9);
        s.hidden.screenshots = true;
        assert_eq!(ids(&mut s), [3, 4, 7], "a favourite stays");
        s.hidden.documents = true;
        assert_eq!(ids(&mut s), [3, 4]);
        // asked for: there
        s.category = category::SCREENSHOTS;
        assert_eq!(ids(&mut s).len(), 7);
        s.category = 0;
        s.album = Some(5);
        assert_eq!(ids(&mut s), [6]);
        s.album = None;
        s.filter = Some(("a".into(), "Screenshots/".into()));
        assert_eq!(ids(&mut s), [2]);
    }

    #[test]
    fn no_more_go_at_once_than_onedrive_takes() {
        assert_eq!(first_of(0..2000, |_| 1).len(), AT_ONCE);
        // (Live Photos are two files each)
        assert_eq!(first_of(0..2000, |_| 2).len(), AT_ONCE / 2);
        assert_eq!(first_of([7, 8].into_iter(), |_| 1), [7, 8]);
    }

    /// The library behind `state()`, for what's written down.
    fn on_disk(s: &State) {
        let db = rusqlite::Connection::open(library_file()).unwrap();
        for i in &s.all {
            db.execute(
                "INSERT OR REPLACE INTO items (id, account, path, video, size, modified) VALUES (?1, ?2, ?3, 0, ?4, 0)",
                rusqlite::params![i.id, i.account, i.path, i.size as i64],
            )
            .unwrap();
        }
    }

    #[test]
    fn quick_sort_notes_and_deletes_nothing_before_the_button() {
        drop(Library::open(&library_file()).unwrap());
        let mut s = state();
        on_disk(&s);
        let month = month_key(s.all[3].when);
        for i in 4..=9 {
            s.images
                .insert(i, Image::from_rgba8(SharedPixelBuffer::new(4, 4)));
        }
        let ui = with_window(s);
        with(open);
        let t = ui.global::<Tidy>();
        t.invoke_choose(Chore::Sort as i32);
        with(|s, _| {
            assert_eq!(s.tidy.groups.len(), 2);
            assert!(s.tidy.groups[1].act == Act::Month(month, 6, 6, 0) && s.tidy.ticked.is_empty());
        });
        t.invoke_tick_group(1);
        assert!(t.get_sorting() && t.get_sort_loaded());
        // the oldest first: 9 to the bin, 8 stays, 7 to the bin and back again, 7 stays
        t.invoke_sort(true);
        t.invoke_sort(false);
        t.invoke_sort(true);
        assert_eq!(t.get_sort_marked(), 2);
        t.invoke_sort_back();
        assert_eq!(t.get_sort_marked(), 1);
        t.invoke_sort(false);
        t.invoke_sort_stop();
        with(|s, _| {
            assert!(
                s.asked_for.is_empty() && s.all.len() == 9,
                "nothing is deleted"
            )
        });
        // what's marked, and the question
        assert!(!t.get_sorting() && t.get_chore() == Chore::Marked as i32);
        with(|s, _| assert_eq!(sorted(&s.tidy.ticked), [9]));
        t.invoke_go();
        with(|s, _| assert_eq!(s.asked_for, [9]));
        assert_eq!(ui.get_ask(), 1);
        ui.set_ask(0);
        // kept after all: it stays on the page, and isn't marked the next time
        t.invoke_tick(9);
        with(|s, ui| {
            refresh(s, ui);
            assert_eq!(s.tidy.groups[0].items.len(), 1);
        });
        t.invoke_choose(Chore::Sort as i32);
        with(|s, _| assert!(s.tidy.groups[1].act == Act::Month(month, 3, 6, 0)));
        // on where it stopped; one that can't be shown can't be binned
        t.invoke_tick_group(1);
        with(|s, ui| {
            assert_eq!(s.tidy.sorter.ids, [6, 5, 4]);
            s.images.remove(&6);
            s.asked.insert(6);
            sorter::see(s, ui);
        });
        t.invoke_sort(true);
        with(|s, _| assert_eq!(s.tidy.sorter.at, 0));
        // gone from the library meanwhile: on to the next
        with(|s, ui| {
            s.all.retain(|i| i.id != 6);
            refresh(s, ui);
            assert_eq!(s.tidy.sorter.at, 1);
        });
        t.invoke_sort(true);
        t.invoke_sort(false);
        assert!(!t.get_sorting(), "the month is done");
        with(|s, _| assert_eq!(sorted(&s.tidy.ticked), [5]));
    }

    #[test]
    fn places_are_ticked_where_they_are_sure() {
        let mut s = state();
        let at = (47.6, -122.3);
        for i in &mut s.all {
            (i.dated, i.model) = (true, Some("phone".into()));
        }
        // 2 is between 1 and 3; 4 comes before the month's others, which have none
        s.placed = HashMap::from([(1, (at, "Seattle".into())), (3, (at, "Seattle".into()))]);
        s.placed.insert(9, ((48.4, -123.3), "Victoria".into()));
        let ui = with_window(s);
        with(open);
        let t = ui.global::<Tidy>();
        t.invoke_choose(Chore::Places as i32);
        t.invoke_seen(0.0, 2000.0, 4);
        pretend::turn();
        with(|s, _| {
            assert_eq!(sorted(&s.tidy.ticked), [2]);
            let of: Vec<_> = s.tidy.groups.iter().map(|g| g.items.len()).collect();
            assert_eq!(of, [1, 5]);
            assert!(s.tidy.groups[0].title.starts_with("Seattle · "));
            assert_eq!(s.tidy.found[&8], (48.4, -123.3));
        });
        // a map before each, which can't be ticked
        let chips = t.get_chips();
        assert_eq!(chips.iter().filter(|c| c.map).count(), 2);
        assert_eq!(chips.row_count(), 8);
    }

    #[test]
    fn a_raw_goes_with_its_jpeg() {
        let mut s = state();
        let raw = Item {
            id: 20,
            path: "Screenshot 1.DNG".into(),
            ..s.all[0].clone()
        };
        s.all.insert(0, raw);
        let ui = with_window(s);
        with(open);
        let t = ui.global::<Tidy>();
        t.invoke_choose(Chore::Screenshots as i32);
        t.invoke_tick_all(false);
        t.invoke_tick(1);
        t.invoke_go();
        with(|s, _| assert_eq!(s.asked_for, [1, 20]));
    }

    #[test]
    fn places_leave_room_for_every_row() {
        let (tops, tall) = places(&[1, 9, 4], 4);
        assert_eq!(
            tops,
            [0.0, HEAD + ROW + GAP, 2.0 * (HEAD + GAP) + 4.0 * ROW]
        );
        assert_eq!(tall, 3.0 * (HEAD + GAP) + 5.0 * ROW);
        assert_eq!(places(&[], 4).1, 0.0);
    }
}
