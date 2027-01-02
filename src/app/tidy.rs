// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! "Tidy up": chores for the whole library, each with its photos in a grid, ticks, and one button.
//! Nothing is done before the button is pressed, and what's done can be undone.

use drivedeck_core::tr;
use std::time::Duration;

use super::*;
use crate::engine::category;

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
}

impl Chore {
    fn of(n: i32) -> Self {
        [Self::Screenshots, Self::Documents, Self::Duplicates]
            .into_iter()
            .find(|c| *c as i32 == n)
            .unwrap_or_default()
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
    NotSure,
}

impl Why {
    fn said(self) -> String {
        match self {
            Self::Favourite => tr!("Favourite"),
            Self::InAlbum => tr!("In an album"),
            Self::Marked => tr!("Has stars or tags"),
            Self::Edited => tr!("Edited"),
            Self::NotSure => tr!("Not sure"),
        }
    }
}

struct One {
    id: i64,
    size: u64,
    why: Option<Why>,
}

#[derive(Default)]
pub(super) struct Page {
    chore: Chore,
    /// The photos under their headings.
    groups: Vec<(String, Vec<One>)>,
    ticked: HashSet<i64>,
    chips: Rc<VecModel<Chip>>,
    heads: Rc<VecModel<ChipHead>>,
    /// How far the grid is scrolled, how much of it is seen, and how many go in a row.
    screen: (f32, f32, usize),
    /// Whose pictures are on screen, or nearly.
    pub near: HashSet<i64>,
}

pub(super) fn connect(ui: &PhotosWindow) {
    let t = ui.global::<Tidy>();
    t.on_open(|| {
        with(open);
    });
    t.on_close(|| {
        with(|s, ui| {
            s.tidy = Page::default();
            let t = ui.global::<Tidy>();
            t.set_on(false);
            t.set_chore(0);
            t.set_chips(ModelRc::default());
            t.set_heads(ModelRc::default());
        });
    });
    t.on_choose(|n| {
        with(|s, ui| match Chore::of(n) {
            Chore::Duplicates => copies_page::open(s, ui),
            chore => {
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
            show(s, ui);
        });
    });
    t.on_tick_group(|n| {
        with(|s, ui| {
            let p = &mut s.tidy;
            let Some((_, of)) = usize::try_from(n).ok().and_then(|n| p.groups.get(n)) else {
                return;
            };
            tick(&mut p.ticked, of.iter().map(|o| o.id));
            show(s, ui);
        });
    });
    t.on_tick_all(|on| {
        with(|s, ui| {
            s.tidy.ticked.clear();
            if on {
                let all = s.tidy.groups.iter().flat_map(|g| &g.1);
                s.tidy.ticked = all.map(|o| o.id).collect();
            }
            show(s, ui);
        });
    });
    t.on_look(|id| {
        with(|s, ui| {
            let all = s.tidy.groups.iter().flat_map(|g| &g.1);
            let lot = all.map(|o| o.id).collect();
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
        with(ask_delete);
    });
}

pub(super) fn open(s: &mut State, ui: &PhotosWindow) {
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
    if ui.global::<Tidy>().get_on() {
        fill(s, ui, false);
    }
}

/// Looks up what the page is about. `anew`: with the ticks it comes with.
fn fill(s: &mut State, ui: &PhotosWindow, anew: bool) {
    let t = ui.global::<Tidy>();
    t.set_chore(s.tidy.chore as i32);
    let Some(of) = s.tidy.chore.category() else {
        s.tidy.groups.clear();
        s.tidy.near.clear();
        t.set_cards(ModelRc::new(VecModel::from(cards(s))));
        return;
    };
    let known: HashSet<i64> = if anew {
        HashSet::new()
    } else {
        s.tidy
            .groups
            .iter()
            .flat_map(|g| &g.1)
            .map(|o| o.id)
            .collect()
    };
    let edited = Library::open(&library_file())
        .and_then(|l| l.edited())
        .unwrap_or_default();
    let albums: HashSet<i64> = (s.albums.iter())
        .filter(|a| a.rule.is_none())
        .flat_map(|a| a.items.iter().copied())
        .collect();
    let mut groups: Vec<(i32, Vec<One>)> = Vec::new();
    for i in s.all.iter().filter(|i| marks::category(s, i) == of) {
        let sure = s.marks.kinds.contains_key(&i.id) || category::is_screenshot(&i.path);
        let marked = s.marks.stars.contains_key(&i.id)
            || s.marks.tags.get(&i.id).is_some_and(|t| !t.is_empty());
        let one = One {
            id: i.id,
            size: i.size,
            why: [
                (s.hearts.contains(&i.id), Why::Favourite),
                (albums.contains(&i.id), Why::InAlbum),
                (marked, Why::Marked),
                (edited.contains(&i.id), Why::Edited),
                (!sure, Why::NotSure),
            ]
            .into_iter()
            .find_map(|(is, why)| is.then_some(why)),
        };
        let month = month_key(i.when);
        match groups.last_mut() {
            Some(g) if g.0 == month => g.1.push(one),
            _ => groups.push((month, vec![one])),
        }
    }
    // (documents are for keeping as often as not: none of them is ticked for you)
    let ticks = s.tidy.chore == Chore::Screenshots;
    let p = &mut s.tidy;
    if anew {
        p.ticked.clear();
        p.screen.0 = 0.0;
    }
    let all: HashSet<i64> = groups.iter().flat_map(|g| &g.1).map(|o| o.id).collect();
    p.ticked.retain(|i| all.contains(i));
    let new = groups.iter().flat_map(|g| &g.1);
    let new = new.filter(|o| ticks && o.why.is_none() && !known.contains(&o.id));
    p.ticked.extend(new.map(|o| o.id));
    p.groups = groups
        .into_iter()
        .map(|(k, of)| {
            (
                words::month_year(k.rem_euclid(12) as u32, k.div_euclid(12)),
                of,
            )
        })
        .collect();
    t.set_hides(match p.chore {
        Chore::Documents => s.hidden.documents,
        _ => s.hidden.screenshots,
    });
    t.set_all_n(all.len() as i32);
    t.set_chips(s.tidy.chips.clone().into());
    t.set_heads(s.tidy.heads.clone().into());
    show(s, ui);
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
    if !t.get_on() || s.tidy.chore.category().is_none() {
        return;
    }
    let (y, h, cols) = s.tidy.screen;
    let cols = cols.max(1);
    let p = &s.tidy;
    let lens: Vec<usize> = p.groups.iter().map(|g| g.1.len()).collect();
    let (tops, tall) = places(&lens, cols);
    let (from, to) = (y - h, y + 2.0 * h);
    let (mut chips, mut heads) = (Vec::new(), Vec::new());
    let mut near = HashSet::new();
    let mut wanted = HashSet::new();
    for (n, ((title, of), top)) in p.groups.iter().zip(&tops).enumerate() {
        let end = tops.get(n + 1).copied().unwrap_or(tall);
        if end < from || *top > to {
            continue;
        }
        let on = of.iter().filter(|o| p.ticked.contains(&o.id)).count();
        heads.push(ChipHead {
            n: n as i32,
            y: *top,
            title: title.into(),
            all: on == of.len(),
        });
        for (k, one) in of.iter().enumerate() {
            let at = top + HEAD + (k / cols) as f32 * ROW;
            if at + ROW < from || at > to {
                continue;
            }
            near.insert(one.id);
            let img = s.images.get(&one.id).cloned();
            if img.is_none() && !s.asked.contains(&one.id) {
                wanted.insert(one.id);
            }
            chips.push(Chip {
                id: one.id as i32,
                col: (k % cols) as i32,
                y: at,
                loaded: img.is_some(),
                img: img.unwrap_or_default(),
                on: p.ticked.contains(&one.id),
                why: one.why.map(Why::said).unwrap_or_default().into(),
            });
        }
    }
    put(&p.chips, chips);
    put(&p.heads, heads);
    let all = p.groups.iter().flat_map(|g| &g.1);
    let (n, room) = all
        .filter(|o| p.ticked.contains(&o.id))
        .fold((0, 0), |(n, room), o| (n + 1, room + o.size));
    t.set_ticked(n);
    t.set_room(how_big(room).into());
    t.set_tall(tall);
    s.tidy.near = near;
    if wanted.is_empty() {
        return;
    }
    let files: Vec<(i64, PathBuf)> = (s.all.iter())
        .filter(|i| wanted.contains(&i.id))
        .filter_map(|i| Some((i.id, s.roots.get(&i.account)?.join(&i.path))))
        .collect();
    let (q, cv) = &*s.queue;
    let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
    // (the last in line is made first)
    for w in files.into_iter().rev() {
        s.asked.insert(w.0);
        q.push(w);
    }
    cv.notify_all();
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
    let all = s.tidy.groups.iter().flat_map(|g| &g.1).map(|o| o.id);
    let all: Vec<i64> = all.filter(|i| s.tidy.ticked.contains(i)).collect();
    let files = |id| {
        let twins = s.doubles.get(&id).map_or(0, |d| d.len());
        1 + twins + usize::from(s.live.contains_key(&id))
    };
    let ids = first_of(all.iter().copied(), files);
    if ids.is_empty() || ui.get_busy() {
        return;
    }
    let mut text = where_deleted_go(s, &those(&s.all, &ids));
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
    s.asked_for = ids;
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
                .flat_map(|g| &g.1)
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
        // gone from the library meanwhile, and one that's new: your own ticks stay
        with(|s, ui| {
            s.all.retain(|i| i.id != 9);
            let new = Item {
                id: 10,
                path: "Screenshot 10.png".into(),
                ..s.all[0].clone()
            };
            s.all.insert(0, new);
            refresh(s, ui);
            assert_eq!(sorted(&s.tidy.ticked), [1, 5, 10]);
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
