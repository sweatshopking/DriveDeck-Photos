// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search by what's in the photos: its switch in Options, how it's going, and what it adds to
//! what the words themselves find.

use super::*;
use crate::content;
use crate::looker::News;
use drivedeck_core::tr;

#[derive(Default)]
pub(super) struct Content {
    pub on: bool,
    /// What was asked for, and what came of it.
    asked: HashSet<String>,
    found: HashMap<String, Found>,
}

impl Content {
    pub fn new(on: bool) -> Self {
        Content {
            on,
            ..Self::default()
        }
    }
}

struct Found {
    /// What the whole phrase fits.
    all: HashSet<i64>,
    /// "dog 2024": these words are found as text, and what the rest fits.
    part: Option<(Vec<String>, HashSet<i64>)>,
}

pub(super) fn connect(ui: &PhotosWindow) {
    ui.global::<F>().on_turn(|| {
        with(|s, ui| {
            let on = !s.content.on;
            let mut st = crate::settings::load();
            st.content = on;
            crate::settings::save(&st);
            s.content = Content::new(on);
            let f = ui.global::<F>();
            f.set_on(on);
            f.set_line("".into());
            if on {
                return look(s);
            }
            std::thread::spawn(|| {
                if let Err(e) = content::forget(&library_file()) {
                    crate::note!("forgetting what photos show: {e}");
                }
                crate::results::due();
                // (turned on again meanwhile: from the start)
                let _ = slint::invoke_from_event_loop(|| {
                    with(|s, ui| {
                        // (what they look like is forgotten too)
                        marks_changed(s, ui);
                        look(s);
                    });
                });
            });
        });
    });
}

/// Looks at what's new, when it's on.
pub(super) fn look(s: &State) {
    if !s.content.on {
        return;
    }
    share_results(s, |s, _| {
        // (turned off meanwhile)
        if !s.content.on {
            return;
        }
        content::start(library_file(), looked_in(s), |news| {
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| told(s, ui, news));
            });
        });
    });
}

/// More is known of what's in the photos: what's typed now may fit more of them.
pub(super) fn afresh(s: &mut State, ui: &PhotosWindow) {
    if !s.content.on {
        return;
    }
    s.content.asked.clear();
    if let Some(m) = quick(|l| l.marks()) {
        s.marks = m;
    }
    if let Some(i) = s.viewing {
        marks::here(s, ui, s.items[i].id);
    }
    albums::shelves(s);
    apply_filter(s);
    show(s, ui);
}

fn told(s: &mut State, ui: &PhotosWindow, news: News) {
    if !s.content.on {
        return;
    }
    let line = match &news {
        News::Fetching(far) => tr!(
            "Fetching what it needs, {} % of 755 MB",
            format!("{:.0}", far * 100.0)
        ),
        News::ToGo(1) => tr!("Looking at your photos, 1 to go"),
        News::ToGo(n) => tr!("Looking at your photos, {} to go", words::grouped(*n)),
        News::Waiting => tr!("Waiting till it's plugged in"),
        News::Done => String::new(),
        News::Problem(e) => e.clone(),
    };
    ui.global::<F>().set_line(line.into());
    if news == News::Done {
        afresh(s, ui);
        share_results(s, |_, _| {});
    }
}

/// The photos that fit a search by what's in them; None: nothing known (yet).
pub(super) fn fits(s: &State, query: &str, words: &[String]) -> Option<HashSet<i64>> {
    if words.is_empty() {
        return None;
    }
    let f = s.content.found.get(query)?;
    let mut out = f.all.clone();
    if let Some((text, rest)) = &f.part {
        out.extend(rest.iter().filter(|id| {
            s.texts
                .get(id)
                .is_some_and(|t| crate::search::matches(t, text))
        }));
    }
    Some(out)
}

/// Finds out what fits, if that's not known yet. It comes a moment later. `typed`: in the search
/// box, where the next letter makes it another one.
pub(super) fn ask(s: &mut State, query: &str, typed: bool) {
    if !s.content.on || s.texts.is_empty() || s.content.asked.contains(query) {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let ask = match typed {
        true => LAST.fetch_add(1, Ordering::AcqRel) + 1,
        false => 0,
    };
    let query = query.to_string();
    if s.content.asked.len() > 200 {
        s.content.asked.clear();
        s.content.found.clear();
    }
    s.content.asked.insert(query.clone());
    let words = crate::search::words(&query);
    // (a number says nothing about a picture; neither does a letter or two, but 犬 does)
    let whole = says(&query);
    let (text, rest) = apart(&words, whole, |w| {
        s.texts
            .values()
            .any(|t| crate::search::matches(t, std::slice::from_ref(w)))
    });
    let rest = (!text.is_empty() && !rest.is_empty())
        .then(|| {
            // (as typed, with its accents)
            query
                .split_whitespace()
                .filter(|t| rest.contains(&crate::places::plain(t).trim().to_string()))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|r| says(r));
    if !whole && rest.is_none() {
        return;
    }
    std::thread::spawn(move || {
        if typed {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        // (while it's typed: only the last one)
        let late = typed && LAST.load(Ordering::Acquire) != ask;
        let phrases: Vec<&str> = whole
            .then_some(query.as_str())
            .into_iter()
            .chain(rest.as_deref())
            .collect();
        let found = match late {
            true => Err(String::new()),
            false => content::find(&library_file(), &phrases),
        };
        let found = found.ok().map(|found| {
            let mut found = found.into_iter();
            let all = whole.then(|| found.next()).flatten().unwrap_or_default();
            let part = rest.and_then(|_| found.next()).map(|f| (text, f));
            Found { all, part }
        });
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                let Some(found) = found.filter(|_| s.content.on) else {
                    // (another time)
                    s.content.asked.remove(&query);
                    return;
                };
                s.content.found.insert(query, found);
                albums::shelves(s);
                apply_filter(s);
                show(s, ui);
            });
        });
    });
}

fn says(phrase: &str) -> bool {
    // (a file's name)
    if phrase.contains(['_', '.', '/']) || phrase.contains(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let n = phrase.chars().filter(|c| c.is_alphabetic()).count();
    n > 2
        || phrase
            .chars()
            .any(|c| c.is_alphabetic() && c as u32 > 0x2e80)
}

/// The words that are found as text somewhere, and the others. `whole`: all of them together are
/// looked for as well. If not, and all are found ("cat" is in "vacation" too), only those that say
/// nothing of a picture count as text.
fn apart(
    words: &[String],
    whole: bool,
    there: impl Fn(&String) -> bool,
) -> (Vec<String>, Vec<String>) {
    let (text, rest): (Vec<String>, Vec<String>) = words.iter().cloned().partition(there);
    if whole || !rest.is_empty() {
        return (text, rest);
    }
    text.into_iter().partition(|w| !says(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_phrases_that_say_something_are_looked_for() {
        assert!(says("dog") && says("犬") && says("собака") && says("개"));
        assert!(
            !says("a")
                && !says("2024")
                && !says("12-24")
                && !says("sun.jpg")
                && !says("two dogs 2024")
        );
        let w: Vec<String> = ["dog", "2024"].map(String::from).to_vec();
        let (text, rest) = apart(&w, false, |w| w == "2024");
        assert_eq!((text, rest), (vec!["2024".into()], vec!["dog".into()]));
        // ("dog" is in a folder's name, "dogma")
        let (text, rest) = apart(&w, false, |_| true);
        assert_eq!((text, rest), (vec!["2024".into()], vec!["dog".into()]));
    }
}
