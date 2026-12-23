// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stars and tags: in the details, for the picked photos, and in the filter.

use super::*;
use crate::library::marks::same;
use drivedeck_core::tr;

pub(super) fn connect(ui: &PhotosWindow) {
    let k = ui.global::<K>();
    k.on_set_stars(|id, n| {
        with(|s, ui| give(s, ui, id, n.clamp(0, 5) as u8));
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
