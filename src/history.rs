// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Back and forward, as in a browser: where you've been, for the mouse's side buttons and
//! Alt with the arrow keys.

/// How many places are remembered.
const MOST: usize = 100;

/// The memory that's open: its photos, what it's called, and whether it's about someone.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Opened {
    pub items: std::collections::HashSet<i64>,
    pub name: String,
    pub person: bool,
}

/// A place in the app, and how it looked when it was left.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spot {
    pub view: i32,
    pub scale: i32,
    pub kind: i32,
    pub stars: u8,
    pub category: u8,
    /// The album whose albums are shown.
    pub inside: i64,
    pub only: Option<String>,
    pub query: String,
    pub filter: Option<(String, String)>,
    pub only_here: bool,
    pub album: Option<i64>,
    /// Which memory it was, when the album is one.
    pub memory: Option<std::rc::Rc<Opened>>,
    pub person: Option<i64>,
    pub browse: (Option<String>, String),
    /// The opened photo.
    pub photo: Option<i64>,
    /// How far the timeline and the stacks were scrolled: not part of which place it is.
    pub scroll: f32,
    pub stacks: f32,
}

impl Spot {
    /// The same page, whatever is open on it. (What's typed in the search box is one place, not one
    /// for each letter.)
    fn same_page(&self, o: &Spot) -> bool {
        let plain = |s: &Spot| Spot {
            query: if s.query.is_empty() { "" } else { "?" }.into(),
            photo: None,
            scroll: 0.0,
            stacks: 0.0,
            // (and which album only on the Albums page)
            inside: if s.view == 1 { s.inside } else { 0 },
            // (which folder is open only matters on the Folders page)
            browse: if s.view == 2 {
                s.browse.clone()
            } else {
                Default::default()
            },
            ..s.clone()
        };
        plain(self) == plain(o)
    }

    /// The same place: from one opened photo to the next isn't a step.
    fn same(&self, o: &Spot) -> bool {
        self.photo.is_some() == o.photo.is_some() && self.same_page(o)
    }
}

#[derive(Default)]
pub struct History {
    went: Vec<Spot>,
    ahead: Vec<Spot>,
}

impl History {
    /// It went from one place to another by itself or by a click.
    pub fn moved(&mut self, from: Spot, to: &Spot) {
        if from.same(to) {
            return;
        }
        if from.photo.is_some() && to.photo.is_none() && from.same_page(to) {
            // (a photo that's closed is a step back, however it was closed)
            if self.went.last().is_some_and(|l| l.same(to)) {
                self.went.pop();
            }
            self.ahead.push(from);
            return;
        }
        self.ahead.clear();
        self.went.push(from);
        if self.went.len() > MOST {
            self.went.remove(0);
        }
    }

    /// The place before this one (or after it) that's still there.
    pub fn go(&mut self, back: bool, now: Spot, there: impl Fn(&Spot) -> bool) -> Option<Spot> {
        let (from, to) = if back {
            (&mut self.went, &mut self.ahead)
        } else {
            (&mut self.ahead, &mut self.went)
        };
        while let Some(s) = from.pop() {
            if there(&s) && !s.same(&now) {
                to.push(now);
                return Some(s);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(view: i32) -> Spot {
        Spot {
            view,
            ..Spot::default()
        }
    }

    #[test]
    fn each_memory_is_a_place_of_its_own() {
        let memory = |name: &str| Spot {
            album: Some(-2),
            memory: Some(std::rc::Rc::new(Opened {
                name: name.into(),
                ..Opened::default()
            })),
            ..page(0)
        };
        let mut h = History::default();
        h.moved(page(0), &memory("Trip: Paris"));
        h.moved(memory("Trip: Paris"), &memory("A big day"));
        assert_eq!(
            h.go(true, memory("A big day"), |_| true),
            Some(memory("Trip: Paris"))
        );
        assert_eq!(h.go(true, memory("Trip: Paris"), |_| true), Some(page(0)));
    }

    #[test]
    fn back_and_forward_like_a_browser() {
        let mut h = History::default();
        let top = Spot {
            scroll: 900.0,
            ..page(0)
        };
        let folder = |p: &str| Spot {
            browse: (Some("a".into()), p.into()),
            ..page(2)
        };
        h.moved(top.clone(), &page(2));
        h.moved(page(2), &folder("Trips/"));
        // (scrolling isn't going anywhere)
        let down = Spot {
            stacks: -50.0,
            ..folder("Trips/")
        };
        h.moved(folder("Trips/"), &down);
        assert_eq!(h.go(true, down.clone(), |_| true), Some(page(2)));
        assert_eq!(h.go(true, page(2), |_| true), Some(top.clone()));
        assert_eq!(h.go(true, top.clone(), |_| true), None);
        assert_eq!(h.go(false, top.clone(), |_| true), Some(page(2)));
        assert_eq!(h.go(false, page(2), |_| true), Some(down));
        // (somewhere new: nothing ahead any more; what's gone is passed over)
        h.moved(folder("Trips/"), &page(1));
        assert_eq!(h.go(false, page(1), |_| true), None);
        assert_eq!(h.go(true, page(1), |s| s.view != 2), Some(top));
    }

    #[test]
    fn a_closed_photo_opens_again_with_forward_only() {
        let mut h = History::default();
        let photo = |id| Spot {
            photo: Some(id),
            ..page(0)
        };
        h.moved(page(0), &photo(1));
        h.moved(photo(1), &photo(2));
        h.moved(photo(2), &page(0));
        assert_eq!(h.go(true, page(0), |_| true), None);
        assert_eq!(h.go(false, page(0), |_| true), Some(photo(2)));
    }

    #[test]
    fn a_search_is_one_place() {
        let mut h = History::default();
        let q = |t: &str| Spot {
            query: t.into(),
            ..page(0)
        };
        for (a, b) in [("", "c"), ("c", "ca"), ("ca", "cat")] {
            h.moved(q(a), &q(b));
        }
        assert_eq!(h.go(true, q("cat"), |_| true), Some(q("")));
        assert_eq!(h.go(false, q(""), |_| true), Some(q("cat")));
    }
}
