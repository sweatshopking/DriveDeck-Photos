// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Quick sort: the photos of a month one by one, each kept or marked with one key. Marking is a note
//! and nothing else: what's marked is shown together afterwards, and only the button there deletes.

use super::*;

/// The longer side of a photo in it.
const BIG: u32 = 2200;

#[derive(Default)]
pub(super) struct Sorter {
    /// What's left of the month, the oldest first, and how far it is.
    pub ids: Vec<i64>,
    pub at: usize,
    /// Those decided since it was opened, to go back.
    past: Vec<usize>,
    marked: usize,
    /// The one being looked at and the next few, as big as they're shown.
    big: HashMap<i64, Image>,
    /// Goes up when others are wanted.
    turn: u64,
}

static TURN: AtomicU64 = AtomicU64::new(0);

/// The month's photos that aren't sorted yet.
pub(super) fn start(s: &mut State, ui: &PhotosWindow, month: i32) {
    let sorted = sorted();
    let raws: HashSet<i64> = crate::together::raws(&s.all).into_values().collect();
    let of = s.all.iter().rev().filter(|i| month_key(i.when) == month);
    let of = of.filter(|i| !raws.contains(&i.id) && !sorted.contains_key(&i.id));
    let ids: Vec<i64> = of.map(|i| i.id).collect();
    let bin = sorted.values().filter(|b| **b).count();
    s.tidy.month = month;
    s.tidy.sorter = Sorter {
        ids,
        marked: bin.min(super::marked(s, &sorted, month)),
        ..Sorter::default()
    };
    ui.global::<Tidy>().set_sorting(true);
    see(s, ui);
}

/// Puts the one it's at on the page; at the end, what was marked.
pub(super) fn see(s: &mut State, ui: &PhotosWindow) {
    let t = ui.global::<Tidy>();
    if !t.get_sorting() {
        return;
    }
    let here: HashMap<i64, usize> = s.all.iter().enumerate().map(|(n, i)| (i.id, n)).collect();
    let o = &mut s.tidy.sorter;
    // (gone from the library meanwhile)
    while o.ids.get(o.at).is_some_and(|i| !here.contains_key(i)) {
        o.at += 1;
    }
    let Some(id) = o.ids.get(o.at).copied() else {
        return stop(s, ui);
    };
    let next: Vec<i64> = o.ids[o.at..].iter().copied().take(3).collect();
    o.big.retain(|i, _| next.contains(i));
    let item = &s.all[here[&id]];
    let img = (o.big.get(&id)).or_else(|| s.images.get(&id)).cloned();
    t.set_sort_loaded(img.is_some());
    t.set_sort_photo(img.unwrap_or_default());
    let when = local_time(item.when);
    t.set_sort_title(words::day_named(&when, true).into());
    t.set_sort_far(tr!("{} of {}", o.at + 1, o.ids.len()).into());
    t.set_sort_marked(o.marked as i32);
    t.set_sort_can_undo(!o.past.is_empty());
    s.tidy.near = next.iter().copied().collect();
    let files: Vec<(i64, PathBuf, bool)> = next
        .iter()
        .filter_map(|i| {
            let i = &s.all[*here.get(i)?];
            Some((
                i.id,
                s.roots.get(&i.account)?.join(&i.path),
                i.video || i.online,
            ))
        })
        .collect();
    let small = files.iter().filter(|f| !s.images.contains_key(&f.0));
    let small: Vec<_> = small.map(|f| (f.0, f.1.clone())).collect();
    super::want(s, small);
    let big = files
        .into_iter()
        .filter(|f| !f.2 && !s.tidy.sorter.big.contains_key(&f.0));
    read(s, big.map(|f| (f.0, f.1)).collect());
}

/// The big ones are read off the window's thread, one at a time, the one being looked at first.
/// (Only what's on this computer: looking fetches nothing.)
fn read(s: &mut State, files: Vec<(i64, PathBuf)>) {
    if files.is_empty() {
        return;
    }
    let turn = TURN.fetch_add(1, Ordering::AcqRel) + 1;
    s.tidy.sorter.turn = turn;
    std::thread::spawn(move || {
        static READING: Mutex<()> = Mutex::new(());
        for (id, file) in files {
            let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
            if TURN.load(Ordering::Acquire) != turn {
                return;
            }
            if crate::storage::files::is_online_only(&file) {
                continue;
            }
            let Some(img) = thumbs::decode(&file) else {
                continue;
            };
            let img = match img.width().max(img.height()) > BIG {
                true => img.thumbnail(BIG, BIG),
                false => img,
            };
            let img = img.into_rgba8();
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                img.as_raw(),
                img.width(),
                img.height(),
            );
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| {
                    let o = &mut s.tidy.sorter;
                    if o.turn == turn {
                        o.big.insert(id, Image::from_rgba8(buf));
                        if o.ids.get(o.at) == Some(&id) {
                            let t = ui.global::<Tidy>();
                            t.set_sort_photo(o.big[&id].clone());
                            t.set_sort_loaded(true);
                        }
                    }
                });
            });
        }
    });
}

/// A small one came: shown until the big one is there.
pub(super) fn came(s: &State, ui: &PhotosWindow) {
    let (t, o) = (ui.global::<Tidy>(), &s.tidy.sorter);
    if t.get_sorting()
        && !t.get_sort_loaded()
        && let Some(img) = o.ids.get(o.at).and_then(|i| s.images.get(i))
    {
        t.set_sort_photo(img.clone());
        t.set_sort_loaded(true);
    }
}

pub(super) fn choose(s: &mut State, ui: &PhotosWindow, bin: bool) {
    let t = ui.global::<Tidy>();
    let Some(id) = s.tidy.sorter.ids.get(s.tidy.sorter.at).copied() else {
        return;
    };
    // (nobody decides about what they haven't seen)
    if !t.get_sorting() || (bin && !t.get_sort_loaded()) || !note(ui, &[id], Some(bin)) {
        return;
    }
    let o = &mut s.tidy.sorter;
    o.past.push(o.at);
    o.marked += usize::from(bin);
    o.at += 1;
    see(s, ui);
}

pub(super) fn back(s: &mut State, ui: &PhotosWindow) {
    let o = &s.tidy.sorter;
    let Some(at) = o.past.last().copied() else {
        return;
    };
    let id = o.ids[at];
    let was = sorted().get(&id) == Some(&true);
    if !note(ui, &[id], None) {
        return;
    }
    let o = &mut s.tidy.sorter;
    o.past.pop();
    o.at = at;
    o.marked -= usize::from(was && o.marked > 0);
    see(s, ui);
}

/// On to what was marked, if anything was.
pub(super) fn stop(s: &mut State, ui: &PhotosWindow) {
    ui.global::<Tidy>().set_sorting(false);
    TURN.fetch_add(1, Ordering::AcqRel);
    s.tidy.sorter = Sorter::default();
    let any = marked(s, &sorted(), s.tidy.month) > 0;
    s.tidy.chore = if any { Chore::Marked } else { Chore::Sort };
    fill(s, ui, true);
}

pub(super) fn sorted() -> HashMap<i64, bool> {
    Library::open(&library_file())
        .and_then(|l| l.quick_sorted())
        .unwrap_or_default()
}

/// Writes it down. Says whether that worked.
pub(super) fn note(ui: &PhotosWindow, ids: &[i64], bin: Option<bool>) -> bool {
    match Library::open(&library_file()).and_then(|l| l.quick_sort(ids, bin)) {
        Ok(()) => true,
        Err(e) => {
            ui.set_note(tr!("That didn't work: {}", e).into());
            ui.set_note_undo(false);
            false
        }
    }
}
