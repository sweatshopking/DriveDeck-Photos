// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Duplicates page: starts the looking, shows what it found, and asks before anything goes.

use drivedeck_core::tr;
use std::time::{Duration, Instant};

use super::*;
use crate::copies::{self, Going, Group, One};

/// As many go at a time: fewer than the OneDrive client takes for an accident.
const FILES: usize = 800;
/// Between two lots.
const GAP: f32 = 14.0;

#[derive(Default)]
pub(super) struct Page {
    /// The question on screen is about what's ticked here.
    pub asking: bool,
    running: bool,
    /// Something changed while it was looking: once more.
    once_more: bool,
    groups: Vec<Group>,
    ticked: HashSet<i64>,
    alike: bool,
    /// The lots of the list: which group, its photos, and what's over them. Only those near the
    /// screen are on the page.
    lots: Vec<(usize, Rc<VecModel<Twin>>, slint::SharedString)>,
    page: Rc<VecModel<Lot>>,
    /// How far the list is scrolled, how much of it is seen, and how many go in a row.
    screen: (f32, f32, usize),
    /// Whose pictures are on screen, or nearly.
    pub near: HashSet<i64>,
}

/// What was ticked, to be looked at once more right before it goes.
pub(super) struct Check {
    groups: Vec<Group>,
    ticked: HashSet<i64>,
}

impl Check {
    /// Leaves only what may still go; says how many were held back.
    pub fn keep_safe(&self, targets: &mut Vec<Target>) -> usize {
        // (those that are only online: what they add up to is asked once more, all at once)
        let some = |g: &&Group| g.items.iter().any(|o| self.ticked.contains(&o.id));
        let far: HashMap<i64, crate::library::cloud::Far> = (self.groups.iter().filter(some))
            .flat_map(|g| g.items.iter().filter(|o| o.online.is_some()))
            .filter_map(|o| Some((o.id, crate::online::far(&o.file)?)))
            .collect();
        let sums = crate::online::sums(&far.values().cloned().collect::<Vec<_>>());
        let as_it_was = |o: &One, stays: bool| {
            let known = far.get(&o.id);
            let Some(f) = known.filter(|f| (f.size, f.modified) == (o.size, o.modified)) else {
                return false;
            };
            match o.online.as_deref() {
                Some("") | None => !stays || crate::online::same_there(f).is_ok(),
                Some(sum) => sums.get(&f.id).is_some_and(|s| s == sum),
            }
        };
        let may = copies::may_go(&self.groups, &self.ticked, &as_it_was);
        let before = targets.len();
        targets.retain(|t| may.contains(&t.root.join(&t.path)));
        before - targets.len()
    }
}

pub(super) fn to_check(s: &State) -> Option<Check> {
    s.copies.asking.then(|| Check {
        // (only the list that's shown: in the other one, one that's merely like it may stay)
        groups: (s.copies.groups.iter())
            .filter(|g| g.alike == s.copies.alike)
            .cloned()
            .collect(),
        ticked: s.asked_for.iter().copied().collect(),
    })
}

/// What's asked about, and where the videos would be of those that stay: a Live Photo's video goes
/// only when one that stays has one too.
pub(super) fn videos_that_stay(s: &State) -> HashMap<(String, String), Vec<PathBuf>> {
    let going: HashSet<i64> = s.asked_for.iter().copied().collect();
    let video = |o: &One| {
        let v = s.live.get(&o.id)?;
        Some(s.roots.get(&v.account)?.join(&v.path))
    };
    let mut out = HashMap::new();
    // (one can be in a lot of the other list too)
    for g in s.copies.groups.iter().filter(|g| g.alike == s.copies.alike) {
        let (go, stay): (Vec<&One>, Vec<&One>) =
            g.items.iter().partition(|o| going.contains(&o.id));
        let videos: Vec<PathBuf> = stay.into_iter().filter_map(video).collect();
        for i in go.iter().filter_map(|o| s.live.get(&o.id).map(|_| o.id)) {
            for p in those(&s.all, &[i]) {
                out.insert((p.account.clone(), p.path.clone()), videos.clone());
            }
        }
    }
    out
}

pub(super) fn connect(ui: &PhotosWindow) {
    let c = ui.global::<C>();
    c.on_open(|| {
        with(open);
    });
    c.on_close(|| {
        with(|s, ui| {
            ui.global::<C>().set_on(false);
            s.copies.lots.clear();
            s.copies.near.clear();
            ui.global::<C>().set_lots(ModelRc::default());
        });
    });
    c.on_list(|alike| {
        with(|s, ui| {
            s.copies.alike = alike;
            list(s, ui);
        });
    });
    c.on_tick(|id| {
        with(|s, ui| tick(s, ui, i64::from(id)));
    });
    c.on_look(|id| {
        with(|s, ui| {
            let id = i64::from(id);
            let lot = group_of(s, id).map(|g| g.items.iter().map(|o| o.id).collect());
            if let Some(lot) = lot {
                look(s, ui, lot, Some(id));
            }
        });
    });
    c.on_fine(|n| {
        with(|s, ui| {
            let at = usize::try_from(n).ok().and_then(|n| s.copies.lots.get(n));
            let Some(g) = at.map(|l| l.0) else { return };
            let key = s.copies.groups[g].key;
            if quick(|l| l.set_no_copy(&key)).is_none() {
                ui.set_note(tr!("That couldn't be saved").into());
                ui.set_note_undo(false);
                return;
            }
            for o in s.copies.groups.remove(g).items {
                s.copies.ticked.remove(&o.id);
            }
            let c = ui.global::<C>();
            c.set_left_n(c.get_left_n() + 1);
            list(s, ui);
        });
    });
    c.on_again(|| {
        with(|s, ui| {
            quick(|l| l.forget_no_copies());
            start(s, ui);
        });
    });
    c.on_all(|| {
        with(tick_all);
    });
    c.on_none(|| {
        with(|s, ui| {
            for g in s.copies.groups.iter().filter(|g| g.alike == s.copies.alike) {
                g.items.iter().for_each(|o| {
                    s.copies.ticked.remove(&o.id);
                });
            }
            show_ticks(s, ui);
        });
    });
    c.on_delete(|| {
        with(ask_delete);
    });
    c.on_seen(|y, h, cols| {
        // (a moment later: the page may be drawn while the state is in use)
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(|s, ui| {
                s.copies.screen = (y, h, cols.max(1) as usize);
                pictures(s, ui);
            });
        });
    });
}

pub(super) fn open(s: &mut State, ui: &PhotosWindow) {
    ui.global::<C>().set_on(true);
    start(s, ui);
}

/// Something came back or changed: what's on the page may not be right any more.
pub(super) fn again(s: &mut State, ui: &PhotosWindow) {
    if ui.global::<C>().get_on() {
        start(s, ui);
    }
}

fn start(s: &mut State, ui: &PhotosWindow) {
    if s.copies.running {
        s.copies.once_more = true;
        return;
    }
    s.copies.running = true;
    let c = ui.global::<C>();
    c.set_line(tr!("Looking through your photos…").into());
    c.set_done(0.0);
    let shown: HashSet<i64> = s.all.iter().map(|i| i.id).collect();
    let roots = s.roots.clone();
    std::thread::spawn(move || {
        let found = carefully(|| compare(&shown, &roots)).and_then(|f| f);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| found_them(s, ui, found));
        });
    });
}

/// Asks what those that are only online add up to, where there's another one of that size.
fn with_sums(mut all: Vec<One>) -> Vec<One> {
    let mut sizes: HashMap<u64, usize> = HashMap::new();
    for o in &all {
        *sizes.entry(o.size).or_default() += 1;
    }
    let far = |o: &One| {
        let twice = o.online.is_some() && o.size > 0 && sizes[&o.size] > 1;
        twice.then(|| crate::online::far(&o.file)).flatten()
    };
    let far: HashMap<i64, crate::library::cloud::Far> =
        all.iter().filter_map(|o| Some((o.id, far(o)?))).collect();
    if far.is_empty() {
        return all;
    }
    let them: Vec<_> = far.values().cloned().collect();
    let sums = crate::online::sums(&them);
    for o in &mut all {
        if let Some(sum) = far.get(&o.id).and_then(|f| sums.get(&f.id)) {
            o.online = Some(sum.clone());
        }
    }
    all
}

fn compare(
    shown: &HashSet<i64>,
    roots: &HashMap<String, PathBuf>,
) -> Result<(Vec<Group>, usize), String> {
    let words = |e: rusqlite::Error| e.to_string();
    let lib = Library::open(&library_file()).map_err(words)?;
    let all: Vec<One> = lib
        .to_compare(crate::glance::online_too())
        .map_err(words)?
        .into_iter()
        .filter(|r| shown.contains(&r.0))
        .filter_map(
            |(id, account, path, video, size, modified, across, online)| {
                Some(One {
                    online: online.then(String::new),
                    file: roots.get(&account)?.join(path),
                    id,
                    account,
                    video,
                    size,
                    modified,
                    across,
                })
            },
        )
        .collect();
    let all = with_sums(all);
    let files: HashMap<i64, (u64, i64)> =
        all.iter().map(|o| (o.id, (o.size, o.modified))).collect();
    let known = Mutex::new(lib.compared().map_err(words)?);
    let fine = lib.no_copies().map_err(words)?;
    let lib = Mutex::new(lib);
    let write = || {
        let lib = lib.lock().unwrap_or_else(|e| e.into_inner());
        let mut known = known.lock().unwrap_or_else(|e| e.into_inner());
        // (not written down: it's only looked at again the next time)
        let _ = lib.put_compared(&mut known, &files);
    };
    let last = Mutex::new((Instant::now(), Instant::now()));
    let tell = |g: Going| {
        let (say, save) = {
            let mut l = last.lock().unwrap_or_else(|e| e.into_inner());
            let say = l.0.elapsed() > Duration::from_millis(120);
            let save = l.1.elapsed() > Duration::from_secs(15);
            if say {
                l.0 = Instant::now();
            }
            if save {
                l.1 = Instant::now();
            }
            (say, save)
        };
        if save {
            write();
        }
        if say {
            let _ = slint::invoke_from_event_loop(move || {
                with(|_, ui| {
                    let c = ui.global::<C>();
                    c.set_done(g.done as f32 / g.of.max(1) as f32);
                    c.set_line(
                        if g.pictures {
                            tr!("Comparing what they look like… {} of {}", g.done, g.of)
                        } else {
                            tr!("Comparing files of the same size…")
                        }
                        .into(),
                    );
                });
            });
        }
    };
    crate::note!("looking for duplicates: {} to compare", all.len());
    let found = copies::find(all, &fine, &known, &AtomicBool::new(false), &tell);
    crate::note!("duplicates: {} found", found.as_ref().map_or(0, Vec::len));
    write();
    Ok((found.unwrap_or_default(), fine.len()))
}

/// What you gave each photo: a heart, albums, stars and tags, as numbers that can be compared.
fn marks_of(s: &State) -> impl Fn(i64) -> HashSet<i64> + '_ {
    let tag_no = RefCell::new(HashMap::<String, i64>::new());
    // (only Photos knows these: the files are the same)
    let told = Library::open(&library_file())
        .and_then(|l| l.told_here())
        .unwrap_or_default();
    move |id: i64| -> HashSet<i64> {
        let heart = s.hearts.contains(&id).then_some(0);
        let in_albums = s
            .albums
            .iter()
            .filter(|a| a.rule.is_none() && a.items.contains(&id));
        // (the files are the same, so what differs in stars and tags is what you gave)
        let mut tags = tag_no.borrow_mut();
        let tagged = s.marks.tags.get(&id).into_iter().flatten().map(|t| {
            let n = tags.len() as i64;
            -100 - *tags.entry(t.to_lowercase()).or_insert(n)
        });
        let stars = s.marks.stars.get(&id).map(|n| -i64::from(*n));
        let kind = s.marks.kinds.get(&id).map(|n| -20 - i64::from(*n).min(50));
        // (a Live Photo's video is only beside that one: the pictures are the same without it)
        let moves = s.live.contains_key(&id).then_some(i64::MIN);
        // (the same place is the same number)
        let place = told
            .get(&id)
            .map(|(lat, lon)| i64::MIN / 2 + (lat * 1e4) as i64 * 10_000_000 + (lon * 1e4) as i64);
        heart
            .into_iter()
            .chain(moves)
            .chain(place)
            .chain(in_albums.map(|a| a.id))
            .chain(tagged)
            .chain(stars)
            .chain(kind)
            .collect()
    }
}

fn found_them(s: &mut State, ui: &PhotosWindow, found: Result<(Vec<Group>, usize), String>) {
    s.copies.running = false;
    if std::mem::take(&mut s.copies.once_more) {
        return start(s, ui);
    }
    let c = ui.global::<C>();
    c.set_line("".into());
    c.set_done(-1.0);
    match found {
        Ok((mut groups, left)) => {
            groups.retain(|g| !g.alike || !stacked::is_one(s, g.items.iter().map(|o| o.id)));
            let marks = marks_of(s);
            // (a lot that was there already keeps the ticks you gave it)
            let before: HashSet<copies::Sum> = s.copies.groups.iter().map(|g| g.key).collect();
            let mut ticked = HashSet::new();
            for g in &groups {
                if before.contains(&g.key) {
                    let ids = g.items.iter().map(|o| o.id);
                    ticked.extend(ids.filter(|id| s.copies.ticked.contains(id)));
                } else {
                    ticked.extend(copies::extra(g, &marks));
                }
            }
            drop(marks);
            s.copies.groups = groups;
            s.copies.ticked = ticked;
            c.set_left_n(left as i32);
            if !c.get_on() && !ui.get_viewing() {
                let n = s.copies.groups.iter().filter(|g| !g.alike).count();
                ui.set_note(
                    match n {
                        0 => tr!("No duplicates found"),
                        n => tr!("{n} photo is here more than once"
                            | "{n} photos are here more than once" % n),
                    }
                    .into(),
                );
                ui.set_note_undo(false);
            }
        }
        Err(e) => {
            crate::note!("looking for duplicates stopped: {e}");
            ui.set_note(tr!("Looking for duplicates stopped: {}", e).into());
            ui.set_note_undo(false);
        }
    }
    still_there(s, ui);
}

/// The library was read again: what went is gone from here too, and what moved is where it is now.
pub(super) fn still_there(s: &mut State, ui: &PhotosWindow) {
    if !s.copies.groups.is_empty() {
        let ids: HashSet<i64> = s
            .copies
            .groups
            .iter()
            .flat_map(|g| g.items.iter().map(|o| o.id))
            .collect();
        let now: HashMap<i64, &Item> = s
            .all
            .iter()
            .filter(|i| ids.contains(&i.id))
            .map(|i| (i.id, i))
            .collect();
        for g in &mut s.copies.groups {
            g.items.retain_mut(|o| {
                let is = now.get(&o.id).filter(|i| i.size == o.size);
                match is.and_then(|i| Some(s.roots.get(&i.account)?.join(&i.path))) {
                    Some(f) => {
                        o.file = f;
                        true
                    }
                    None => false,
                }
            });
        }
        s.copies.groups.retain(|g| g.items.len() > 1);
        let left: HashSet<i64> = s
            .copies
            .groups
            .iter()
            .flat_map(|g| g.items.iter().map(|o| o.id))
            .collect();
        s.copies.ticked.retain(|id| left.contains(id));
        // (the one that would have stayed went: one of the ticked ones stays instead)
        for g in &s.copies.groups {
            if g.items.iter().all(|o| s.copies.ticked.contains(&o.id)) {
                s.copies.ticked.remove(&g.items[0].id);
            }
        }
    }
    if ui.global::<C>().get_on() {
        list(s, ui);
    }
}

fn group_of(s: &State, id: i64) -> Option<&Group> {
    let shown = s.copies.lots.iter();
    shown
        .map(|l| &s.copies.groups[l.0])
        .find(|g| g.items.iter().any(|o| o.id == id))
}

/// Puts the chosen list on the page.
fn list(s: &mut State, ui: &PhotosWindow) {
    let c = ui.global::<C>();
    let alike = s.copies.alike;
    let same_n = s.copies.groups.iter().filter(|g| !g.alike).count();
    c.set_same_n(same_n as i32);
    c.set_alike_n((s.copies.groups.len() - same_n) as i32);
    c.set_alike(alike);
    let all: HashMap<i64, &Item> = {
        let ids: HashSet<i64> = s
            .copies
            .groups
            .iter()
            .flat_map(|g| g.items.iter().map(|o| o.id))
            .collect();
        let them = s.all.iter().filter(|i| ids.contains(&i.id));
        them.map(|i| (i.id, i)).collect()
    };
    let mut lots = Vec::new();
    let of_list = s.copies.groups.iter().enumerate();
    for (n, g) in of_list.filter(|(_, g)| g.alike == alike) {
        let mut items: Vec<&One> = g.items.iter().collect();
        if alike {
            // (the best one first)
            let pixels = |o: &One| u64::from(o.across.0) * u64::from(o.across.1);
            items.sort_by_key(|o| std::cmp::Reverse((pixels(o), o.size)));
        } else {
            items.sort_by_key(|o| s.copies.ticked.contains(&o.id));
        }
        let twins: Vec<Twin> = items
            .into_iter()
            .map(|o| twin(s, o, all.get(&o.id).copied()))
            .collect();
        let videos = g.items.iter().all(|o| o.video);
        let how_many = g.items.len() as u64;
        let mut title = if videos {
            words::counted(0, how_many)
        } else {
            words::counted(how_many, 0)
        };
        if !alike {
            title = tr!("{} · {} EACH", title, how_big(g.items[0].size));
        }
        let twins = Rc::new(VecModel::from(twins));
        lots.push((n, twins, title.into()));
    }
    s.copies.lots = lots;
    // (all of it is new: nothing of the last list stays on the page)
    s.copies.page = Rc::default();
    c.set_lots(s.copies.page.clone().into());
    tally(s, ui);
    pictures(s, ui);
}

fn twin(s: &State, o: &One, item: Option<&Item>) -> Twin {
    let name = o.file.file_name().unwrap_or_default().to_string_lossy();
    let mut about = Vec::new();
    let heart = s.hearts.contains(&o.id).then(|| tr!("Favourite"));
    let albums = s
        .albums
        .iter()
        .filter(|a| a.rule.is_none() && a.items.contains(&o.id));
    let mine: Vec<String> = heart
        .into_iter()
        .chain(albums.map(|a| tr!("In {}", a.name)))
        .collect();
    if !mine.is_empty() {
        about.push(mine.join(" · "));
    }
    if let Some(i) = item {
        let mut at = s.names.get(&i.account).cloned().unwrap_or_default();
        let folder = folder_of(&i.path).trim_end_matches('/');
        if !folder.is_empty() {
            at = format!("{at}/{folder}");
        }
        about.push(at);
        let mut size = how_big(o.size);
        if o.across.0 > 0 {
            size = format!("{} × {} · {size}", o.across.0, o.across.1);
        }
        about.push(size);
        about.push(words::date(&local_time(i.when)));
    }
    Twin {
        id: o.id as i32,
        img: Image::default(),
        loaded: false,
        name: name.as_ref().into(),
        about: about.join("\n").into(),
        gone: s.copies.ticked.contains(&o.id),
    }
}

/// How tall a row of them is: as the longest name and folder need.
fn row_of(twins: &VecModel<Twin>) -> f32 {
    twins.iter().fold(238.0, |tall: f32, t| {
        let name = 18.0 * lines(&t.name, 13.0) as f32;
        let about = 15.0 * lines(&t.about, 11.0) as f32;
        tall.max(162.0 + name + 2.0 + about + 16.0)
    })
}

/// How many lines a text takes at most, 178 pixels wide. (Reckoned with wide letters: a line too many
/// is only a little room, one too few would be cut off.)
fn lines(text: &str, size: f32) -> usize {
    let wide = |c: char| match c {
        'm' | 'w' | 'M' | 'W' | '@' => 0.95,
        ' ' | '.' | ',' | 'i' | 'l' | 'j' | '/' | '-' => 0.42,
        '\u{1100}'.. => 1.05,
        _ => 0.66,
    };
    let most = 176.0 / size;
    text.split('\n')
        .map(|line| {
            let (mut n, mut at) = (1, 0.0);
            for word in line.split_inclusive(' ') {
                let w: f32 = word.trim_end().chars().map(wide).sum();
                if at > 0.0 && at + w > most {
                    (n, at) = (n + 1, 0.0);
                }
                // (one longer than a line is broken)
                for c in word.chars() {
                    if c != ' ' && at + wide(c) > most {
                        (n, at) = (n + 1, 0.0);
                    }
                    at += wide(c);
                }
            }
            n
        })
        .sum()
}

/// What's ticked in the list, lot by lot.
fn all_ticked(s: &State) -> impl Iterator<Item = Vec<&One>> {
    s.copies.lots.iter().map(|l| {
        let items = s.copies.groups[l.0].items.iter();
        items.filter(|o| s.copies.ticked.contains(&o.id)).collect()
    })
}

/// What of it goes at a time: whole lots.
fn ticked(s: &State) -> Vec<&One> {
    let (mut out, mut files) = (Vec::new(), 0);
    for lot in all_ticked(s) {
        // (a Live Photo is two)
        let more = lot.len() + lot.iter().filter(|o| s.live.contains_key(&o.id)).count();
        if !out.is_empty() && files + more > FILES {
            break;
        }
        files += more;
        out.extend(lot);
    }
    out
}

fn tally(s: &State, ui: &PhotosWindow) {
    let c = ui.global::<C>();
    let (n, room) = all_ticked(s)
        .flatten()
        .fold((0, 0), |(n, room), o| (n + 1, room + o.size));
    c.set_ticked(n);
    c.set_at_once(ticked(s).len() as i32);
    c.set_room(how_big(room).into());
}

fn tick(s: &mut State, ui: &PhotosWindow, id: i64) {
    let on = !s.copies.ticked.contains(&id);
    let Some(g) = group_of(s, id) else { return };
    let others = g.items.iter().filter(|o| o.id != id);
    if on && others.clone().all(|o| s.copies.ticked.contains(&o.id)) {
        ui.set_note(tr!("One of them has to stay. Untick another one first").into());
        ui.set_note_undo(false);
        return;
    }
    if on {
        s.copies.ticked.insert(id);
    } else {
        s.copies.ticked.remove(&id);
    }
    show_ticks(s, ui);
}

/// Ticks everything of lower quality, or every extra copy, in the whole list.
fn tick_all(s: &mut State, ui: &PhotosWindow) {
    let (mut on, mut left) = (Vec::new(), false);
    {
        let marks = marks_of(s);
        for g in s.copies.groups.iter().filter(|g| g.alike == s.copies.alike) {
            let go = copies::lesser(g, &marks);
            left |= go.len() + 1 < g.items.len();
            on.push((g.items.iter().map(|o| o.id).collect::<Vec<_>>(), go));
        }
    }
    for (all, go) in on {
        for id in all {
            if go.contains(&id) {
                s.copies.ticked.insert(id);
            } else {
                s.copies.ticked.remove(&id);
            }
        }
    }
    show_ticks(s, ui);
    ui.set_note(
        match (left, s.copies.alike) {
            (false, _) => String::new(),
            (true, true) => tr!("Some are left for you to decide: favourites, photos in albums, and ones that are just as good"),
            (true, false) => tr!("Some are left for you to decide: favourites, and photos in albums"),
        }
        .into(),
    );
    ui.set_note_undo(false);
}

fn show_ticks(s: &State, ui: &PhotosWindow) {
    for (_, twins, _) in &s.copies.lots {
        for (n, mut t) in twins.iter().enumerate() {
            let on = s.copies.ticked.contains(&i64::from(t.id));
            if t.gone != on {
                t.gone = on;
                twins.set_row_data(n, t);
            }
        }
    }
    tally(s, ui);
}

fn ask_delete(s: &mut State, ui: &PhotosWindow) {
    let ids: Vec<i64> = ticked(s).iter().map(|o| o.id).collect();
    if ids.is_empty() || ui.get_busy() {
        return;
    }
    let these = those(&s.all, &ids);
    let mut text = where_deleted_go(s, &these);
    let going: HashSet<i64> = ids.iter().copied().collect();
    let went = |id: &i64| going.contains(id);
    let of: Vec<&Group> = s
        .copies
        .groups
        .iter()
        .filter(|g| g.items.iter().any(|o| went(&o.id)))
        .collect();
    if s.copies.alike {
        let best = of
            .iter()
            .all(|g| copies::best(g).is_none_or(|b| !went(&b.id)));
        text.push_str(&if best {
            tr!(" The best one of each stays.")
        } else {
            tr!(" One of each stays.")
        });
        text.push_str(&tr!(" These only look the same: an edited or cropped photo can be among them, so look through them first."));
    } else {
        text.push_str(&tr!(" One of each stays."));
    }
    // (an account that has none of it any more)
    let bare: usize = of
        .iter()
        .map(|g| {
            let accounts = |gone: bool| -> HashSet<&str> {
                let these = g.items.iter().filter(|o| went(&o.id) == gone);
                these.map(|o| o.account.as_str()).collect()
            };
            accounts(true).difference(&accounts(false)).count()
        })
        .sum();
    if bare > 0 {
        text.push_str(&tr!(
            " For {} of them, the one that stays is in another account.",
            words::grouped(bare)
        ));
    }
    if all_ticked(s).flatten().count() > ids.len() {
        text.push_str(&tr!(" That's as many as go at a time, because OneDrive stops when too many files are gone at once. The others stay ticked."));
    }
    ui.set_ask_title(
        match ids.len() {
            1 => tr!("Delete this duplicate?"),
            n => tr!("Delete this {n} duplicate?" | "Delete these {n} duplicates?" % n),
        }
        .into(),
    );
    ui.set_ask_text(text.into());
    ui.set_ask_error("".into());
    ui.set_ask_name("".into());
    s.asked_for = ids;
    s.copies.asking = true;
    ui.set_ask(1);
}

/// Opens one of a lot in the viewer; its arrows go through that lot only.
pub(super) fn look(s: &mut State, ui: &PhotosWindow, lot: HashSet<i64>, first: Option<i64>) {
    s.items = s
        .all
        .iter()
        .filter(|i| lot.contains(&i.id))
        .cloned()
        .collect();
    if s.items.is_empty() {
        s.lot = None;
        return apply_filter(s);
    }
    let at = first.and_then(|id| s.items.iter().position(|i| i.id == id));
    s.lot = Some(lot);
    s.viewing = Some(at.unwrap_or(0));
    apply_filter(s);
    if let Some(i) = s.viewing {
        super::open(s, ui, i);
    }
}

/// The viewer closes: the photos under the page are what they were.
pub(super) fn looked(s: &mut State, ui: &PhotosWindow) {
    s.lot = None;
    s.viewing = None;
    apply_filter(s);
    ui.set_content_height(s.layout.height + 140.0);
    ui.set_scroll_y(-s.scroll);
    show(s, ui);
}

/// The pictures of what's on screen: asked for, and put on the page as they come; those far from it
/// are let go of.
pub(super) fn pictures(s: &mut State, ui: &PhotosWindow) {
    if !ui.global::<C>().get_on() {
        return;
    }
    let (y, h, cols) = s.copies.screen;
    let mut top = 0.0;
    let mut near = HashSet::new();
    let mut wanted = Vec::new();
    let mut rows = Vec::new();
    for (at, (n, twins, title)) in s.copies.lots.iter().enumerate() {
        // (as tall as ui/copies.slint makes it)
        let row = row_of(twins);
        let tall = 46.0 + row * twins.row_count().div_ceil(cols.max(1)) as f32;
        let is_near = top + tall > y - h && top < y + 2.0 * h;
        if is_near {
            rows.push(Lot {
                items: twins.clone().into(),
                title: title.clone(),
                y: top,
                n: at as i32,
                row,
            });
        }
        top += tall + GAP;
        for (k, mut t) in twins.iter().enumerate() {
            let id = i64::from(t.id);
            if !is_near {
                if t.loaded {
                    (t.img, t.loaded) = (Image::default(), false);
                    twins.set_row_data(k, t);
                }
                continue;
            }
            near.insert(id);
            if t.loaded {
                continue;
            }
            if let Some(img) = s.images.get(&id) {
                (t.img, t.loaded) = (img.clone(), true);
                twins.set_row_data(k, t);
            } else if !s.asked.contains(&id)
                && let Some(o) = s.copies.groups[*n].items.iter().find(|o| o.id == id)
            {
                wanted.push((id, o.file.clone()));
            }
        }
    }
    s.copies.near = near;
    ui.global::<C>().set_tall(top);
    // (what stays on the page isn't made anew)
    let page = &s.copies.page;
    let mut k = 0;
    for row in rows {
        while page.row_data(k).is_some_and(|p| p.n < row.n) {
            page.remove(k);
        }
        match page.row_data(k) {
            Some(p) if p.n == row.n => {
                if p.y != row.y {
                    page.set_row_data(k, row);
                }
            }
            _ => page.insert(k, row),
        }
        k += 1;
    }
    while page.row_count() > k {
        page.remove(k);
    }
    if !wanted.is_empty() {
        let (q, cv) = &*s.queue;
        let mut q = q.lock().unwrap();
        // (the last in line is made first)
        for w in wanted.into_iter().rev() {
            s.asked.insert(w.0);
            q.push(w);
        }
        cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_as_tall_as_its_longest_name() {
        assert_eq!(lines("IMG_2041.jpg", 13.0), 1);
        assert_eq!(lines("", 13.0), 1);
        assert_eq!(lines("a\nb\nc", 11.0), 3);
        assert_eq!(lines(&"x".repeat(100), 13.0), 5, "no spaces: broken");
        assert!(lines(&"写真".repeat(20), 13.0) > lines(&"ab".repeat(20), 13.0));
        let twin = |name: &str| Twin {
            name: name.into(),
            about: "Folder\n4000 × 3000 · 3 MB\n1 Jan 2027".into(),
            ..Twin::default()
        };
        let row = |names: &[&str]| {
            row_of(&VecModel::from(
                names.iter().map(|n| twin(n)).collect::<Vec<_>>(),
            ))
        };
        let short = row(&["a.jpg", "b.jpg"]);
        assert!(short >= 238.0 && row(&["a.jpg", &"x".repeat(100)]) > short + 60.0);
    }
}
