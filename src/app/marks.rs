// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stars, tags, and categories: in the details, for the picked photos, and in the filter.

use super::*;
use crate::changes::marked::Written;
use crate::engine::category;
use crate::engine::marks_in::Say;
use crate::library::marks::same;
use drivedeck_core::tr;

/// In the filter, and in the menu: those in no category.
pub(super) const NONE: u8 = 100;
/// In the menu: as Photos suggests; in the filter: every one.
const ANY: u8 = 101;

/// A photo's category: the one you gave, or else the one it looks like. 0: none.
pub(super) fn category(s: &State, i: &Item) -> u8 {
    s.marks.kinds.get(&i.id).copied().unwrap_or_else(|| {
        if category::is_screenshot(&i.path) {
            category::SCREENSHOTS
        } else if s.reading.receipts().contains(&i.id) {
            category::DOCUMENTS
        } else {
            s.marks.like.get(&i.id).copied().unwrap_or(0)
        }
    })
}

/// The menu with the categories: for a photo (-1: the picked ones), or for the filter (-2), which
/// says how many there are.
fn categories(s: &State, ui: &PhotosWindow, id: i32) {
    let row = |id: u8, text: String, ticked: bool| MenuRow {
        id: id.into(),
        text: text.into(),
        ticked,
        ..MenuRow::default()
    };
    let line = || MenuRow {
        line: true,
        ..MenuRow::default()
    };
    let mut rows = Vec::new();
    if id == -2 {
        let mut many = [0usize; 256];
        for i in &s.all {
            many[usize::from(category(s, i))] += 1;
        }
        let counted = |n: u8, as_: u8| MenuRow {
            keys: words::grouped(many[usize::from(n)]).into(),
            ..row(as_, category::name(n), s.category == as_)
        };
        rows.extend(category::ALL.map(|n| counted(n, n)));
        rows.push(line());
        rows.push(counted(0, NONE));
        rows.push(row(ANY, tr!("Every category"), s.category == 0));
    } else {
        let ids: HashSet<i64> = about(s, ui, id.into()).into_iter().collect();
        let mut of: Vec<u8> = (s.items.iter())
            .filter(|i| ids.contains(&i.id))
            .map(|i| category(s, i))
            .collect();
        of.sort_unstable();
        of.dedup();
        rows.extend(category::ALL.map(|n| row(n, category::name(n), of == [n])));
        rows.push(line());
        rows.push(row(NONE, category::name(0), of == [0]));
        if ids.iter().any(|i| s.marks.kinds.contains_key(i)) {
            rows.push(row(ANY, tr!("As Photos suggests"), false));
        }
    }
    ui.global::<K>()
        .set_categories(ModelRc::new(VecModel::from(rows)));
}

fn chosen(s: &mut State, ui: &PhotosWindow, id: i32, n: u8) {
    if id == -2 {
        s.category = if n == ANY || n == s.category { 0 } else { n };
        return filtered(s, ui);
    }
    let ids = about(s, ui, id.into());
    let kind = (n != ANY).then_some(n % NONE);
    mark(
        s,
        ui,
        |n| match (kind, n) {
            (_, 0) => tr!("Nothing changed"),
            (None, n) => tr!("{} sorted as Photos suggests", words::photos(n)),
            (Some(0), n) => tr!("{} in no category now", words::photos(n)),
            (Some(k), n) => tr!("{} now in “{}”", words::photos(n), category::name(k)),
        },
        |l| Ok(Change::Marked(l.set_kind(&ids, kind)?)),
    );
}

pub(super) fn connect(ui: &PhotosWindow) {
    let k = ui.global::<K>();
    k.on_set_stars(|id, n| {
        with(|s, ui| give(s, ui, id, n.clamp(0, 5) as u8));
    });
    k.on_list_categories(|id| {
        with(|s, ui| categories(s, ui, id));
    });
    k.on_choose_category(|id, n| {
        with(|s, ui| chosen(s, ui, id, n.clamp(0, 255) as u8));
    });
    k.on_ask_tag(|id| {
        with(|s, ui| ask(s, ui, id, 13));
    });
    k.on_do_tag(|name| {
        with(|s, ui| {
            let ids = std::mem::take(&mut s.asked_for);
            tag(s, ui, &ids, &name, true);
            ui.invoke_end_ask();
        });
    });
    k.on_no_tag(|id, name| {
        with(|s, ui| {
            let ids = about(s, ui, i64::from(id));
            tag(s, ui, &ids, &name, false);
        });
    });
    k.on_find_tag(|name| {
        with(|s, ui| {
            from_the_top(s, ui);
            s.query = name.to_string();
            ui.set_search_text(name);
            filtered(s, ui);
        });
    });
    k.on_turn_files(|| {
        with(|s, ui| {
            let mut st = crate::settings::load();
            st.marks_in_files = !st.marks_in_files;
            crate::settings::save(&st);
            options(s, ui);
        });
    });
    k.on_all_into_files(|| {
        with(|s, ui| {
            let Some(all) = unwritten(s) else {
                return;
            };
            ui.global::<K>().set_unwritten(0);
            ui.set_note(tr!("Saving the stars and tags in the photos…").into());
            ui.set_note_undo(false);
            send(s, all, Tell::All);
        });
    });
}

/// Photos on this computer whose files lack what you said about them, and what that is.
fn unwritten(s: &State) -> Option<Vec<(i64, Say)>> {
    quick(|l| {
        let mut all = l.marks_unwritten(|a| s.roots.contains_key(a))?;
        // (OneDrive on Windows has those that are only online in the folder too: their turn comes when they're here)
        if cfg!(windows) {
            let here = |id| {
                let (account, path) = l.place_of(id).ok()??;
                Some(!files::is_online_only(&s.roots.get(&account)?.join(path)))
            };
            all.retain(|t| here(t.0).unwrap_or(false));
        }
        Ok(all)
    })
}

/// How it stands with the photos' own files, for the options.
pub(super) fn options(s: &State, ui: &PhotosWindow) {
    let on = crate::settings::load().marks_in_files;
    let k = ui.global::<K>();
    k.set_in_files(on);
    let left = if on {
        unwritten(s).map_or(0, |v| v.len())
    } else {
        0
    };
    k.set_unwritten(left as i32);
}

/// What just changed goes into the photos' files too, if that's turned on.
pub(super) fn into_files(s: &State, c: &mut Change) {
    // (a category is only ever Photos' own)
    if let Change::Marked(b) = c
        && !b.known.is_empty()
        && crate::settings::load().marks_in_files
    {
        b.in_files = true;
        send(s, b.known.clone(), Tell::Faults);
    }
}

/// Taken back: in the files it went into too, whether or not it's still turned on.
pub(super) fn back_in_files(s: &State, these: Vec<(i64, Say)>) {
    if !these.is_empty() {
        send(s, these, Tell::Faults);
    }
}

/// Photos are other ones inside now, maybe as they were before they got their stars and tags: those go in
/// again, or another computer would take the old ones for the last word.
pub(super) fn after_edits(s: &State, ids: &HashSet<i64>) {
    if !ids.is_empty() && crate::settings::load().marks_in_files {
        let mut these = unwritten(s).unwrap_or_default();
        these.retain(|t| ids.contains(&t.0));
        if !these.is_empty() {
            send(s, these, Tell::Nothing);
        }
    }
}

/// What's said of it when it's done.
#[derive(Clone, Copy, PartialEq)]
enum Tell {
    All,
    /// Only when something couldn't be.
    Faults,
    /// (what was said of the edit stays, with its Undo)
    Nothing,
}

/// `these`: photos, and which of their stars and tags (what's known of them when it's their turn).
fn send(s: &State, these: Vec<(i64, Say)>, tell: Tell) {
    let roots = s.roots.clone();
    // (each lot takes its turn, so that a few thousand don't keep what's done meanwhile waiting)
    let mut lots: Vec<Vec<(i64, Say)>> = these.chunks(64).map(<[_]>::to_vec).collect();
    lots.reverse();
    let (mut working, mut turn) = (Working::new(), Turn::take());
    std::thread::spawn(move || {
        let mut all = Written::default();
        let mut wrong = None;
        while let Some(lot) = lots.pop() {
            turn.wait();
            // (before and after: a scan that ends in between must look again too)
            CHANGES.fetch_add(1, Ordering::AcqRel);
            let done = carefully(|| {
                let l = Library::open(&library_file())?;
                let mut of = Vec::new();
                for (id, about) in lot {
                    // (where it is now: what went before may have moved it)
                    if let Some((account, path)) = l.place_of(id)?
                        && let Some(root) = roots.get(&account).cloned()
                    {
                        let t = Target {
                            account,
                            root,
                            path,
                        };
                        of.push((t, about));
                    }
                }
                changes::marked::write(&l, &of, &before_marks())
            });
            CHANGES.fetch_add(1, Ordering::AcqRel);
            match done {
                Ok(Ok(w)) => all.add(w),
                Ok(Err(e)) => wrong = Some(e.to_string()),
                Err(e) => wrong = Some(e),
            }
            if wrong.is_some() || CLOSED.load(Ordering::Acquire) || lots.is_empty() {
                break;
            }
            (working, turn) = (Working::new(), Turn::take());
        }
        drop(turn);
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                known_changed();
                if all.news {
                    load();
                }
                let text = report(&all, wrong, tell == Tell::All);
                if let Some(text) = text.filter(|_| tell != Tell::Nothing) {
                    ui.set_note(text.into());
                    ui.set_note_undo(false);
                }
            });
        });
        drop(working);
    });
}

/// `told`: also when all went well.
fn report(w: &Written, wrong: Option<String>, told: bool) -> Option<String> {
    let done =
        (told && w.done > 0).then(|| tr!("Stars and tags saved in {}", words::photos(w.done)));
    let failed = (w.failed > 0).then(|| {
        tr!(
            "Only Photos has the stars and tags of {}: {}",
            words::photos(w.failed),
            w.why.as_deref().unwrap_or_default()
        )
    });
    let wrong = wrong.map(|e| tr!("That didn't work: {}", e));
    let all: Vec<String> = [done, failed, wrong].into_iter().flatten().collect();
    (told || !all.is_empty()).then(|| all.join(" · "))
}

fn give(s: &mut State, ui: &PhotosWindow, id: i32, n: u8) {
    let ids = about(s, ui, i64::from(id));
    mark(
        s,
        ui,
        |changed| match (n, changed) {
            (0, 0) => tr!("No stars"),
            (0, 1) => tr!("Stars taken away"),
            (0, c) => tr!("Stars taken away from {}", words::photos(c)),
            (n, 0 | 1) => line(n),
            (n, c) => format!("{} · {}", line(n), words::photos(c)),
        },
        |l| Ok(Change::Marked(l.set_stars(&ids, n)?)),
    );
}

/// "★★★"
pub(super) fn line(n: u8) -> String {
    "★".repeat(n.into())
}

fn tag(s: &mut State, ui: &PhotosWindow, ids: &[i64], name: &str, on: bool) {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return;
    }
    // (one there is already keeps its capitals)
    let all = s.marks.all_tags();
    let name = all
        .into_iter()
        .map(|t| t.0)
        .find(|t| same(t, &name))
        .unwrap_or(name);
    mark(
        s,
        ui,
        |n| match (on, n) {
            (true, 0) => tr!("Tagged “{}” already", name),
            (true, n) => tr!("{} tagged “{}”", words::photos(n), name),
            (false, n) => tr!("“{}” taken away from {}", name, words::photos(n)),
        },
        |l| Ok(Change::Marked(l.set_tag(ids, &name, on)?)),
    );
    // (they're searched for too)
    find_texts(s);
}

/// The tags with what's typed in them, the most used first, and that as a new one.
pub(super) fn offer(s: &State, ui: &PhotosWindow, typed: &str) {
    let t = typed.trim().to_lowercase();
    let mut all = s.marks.all_tags();
    let new = !t.is_empty() && !all.iter().any(|a| a.0.to_lowercase() == t);
    all.retain(|a| a.0.to_lowercase().contains(&t));
    all.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut names: Vec<slint::SharedString> = all.iter().map(|a| a.0.as_str().into()).collect();
    very_one_first(&mut names, typed);
    ui.set_ask_new(if new { typed.trim() } else { "" }.into());
    ui.set_ask_folders(ModelRc::new(VecModel::from(names)));
}

/// Those of the photo being looked at.
pub(super) fn here(s: &State, ui: &PhotosWindow, id: i64) {
    let k = ui.global::<K>();
    k.set_stars(s.marks.stars.get(&id).copied().unwrap_or(0).into());
    let of = s.items.iter().find(|i| i.id == id);
    k.set_category(match of.map_or(0, |i| category(s, i)) {
        0 => "".into(),
        n => category::name(n).into(),
    });
    k.set_suggested(!s.marks.kinds.contains_key(&id));
    let rows: Vec<TagRow> = beside(s.marks.tags.get(&id).map_or(&[], Vec::as_slice))
        .into_iter()
        .map(|r| TagRow {
            tags: ModelRc::new(VecModel::from(
                r.iter().map(|t| t.as_str().into()).collect::<Vec<_>>(),
            )),
        })
        .collect();
    k.set_tags(ModelRc::new(VecModel::from(rows)));
}

/// As many as fit in each row of the details, 296 wide.
fn beside(tags: &[String]) -> Vec<&[String]> {
    let wide = |t: &String| {
        let letters: f32 = t
            .chars()
            .map(|c| if c as u32 > 0x2e80 { 13.5 } else { 7.6 })
            .sum();
        letters.min(236.0) + 46.0
    };
    let (mut rows, mut from, mut w) = (Vec::new(), 0, 0.0);
    for (i, t) in tags.iter().enumerate() {
        w += wide(t);
        if w > 302.0 && i > from {
            rows.push(&tags[from..i]);
            (from, w) = (i, wide(t));
        }
    }
    if from < tags.len() {
        rows.push(&tags[from..]);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_in_rows() {
        let t: Vec<String> = ["Beach", "Tom & Zoë", "Seattle", "Summer holidays", "x"]
            .map(String::from)
            .to_vec();
        let rows = beside(&t);
        assert_eq!(rows.concat(), t);
        assert_eq!((rows.len(), rows[0].len()), (2, 3));
        assert!(beside(&[]).is_empty());
        assert_eq!(beside(&["y".repeat(150)]).len(), 1);
    }
}
