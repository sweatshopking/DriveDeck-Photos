// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stars, tags, and categories: in the details, for the picked photos, and in the filter.

use super::*;
use crate::engine::category;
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
