// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Picks the photo whose sky goes into the one being edited, from the photos that are in Photos.
//! First those with a sky, which are looked for while it's open (and only once); or all of them.
//! Never one from the private place.

use std::path::Path;

use super::*;
use crate::editor;
use crate::engine::sky;

#[derive(Default)]
pub(super) struct Page {
    /// The photos to choose from, the newest first, and those with a sky.
    all: Vec<One>,
    with: Vec<usize>,
    /// Every photo, not only those with a sky.
    every: bool,
    page: Rc<VecModel<SkyTile>>,
    /// Which are on the page.
    shown: std::ops::Range<usize>,
    /// How far the list is scrolled, how much of it is seen, how many go in a row, and how tall one is.
    screen: (f32, f32, usize, f32),
    /// Whose pictures are on screen, or nearly.
    pub near: HashSet<i64>,
}

#[derive(Clone)]
struct One {
    id: i64,
    file: PathBuf,
    when: i64,
    size: u64,
}

/// The opening that's on screen: a search for skies ends with it.
static OPENED: AtomicU64 = AtomicU64::new(0);

pub(super) fn connect(ui: &PhotosWindow) {
    let g = ui.global::<Q>();
    g.on_open(|| {
        with(open);
    });
    g.on_close(|| {
        with(close);
    });
    g.on_list(|every| {
        with(|s, ui| {
            s.skies.every = every;
            ui.global::<Q>().set_every(every);
            ui.global::<Q>().set_problem("".into());
            list(s, ui, true);
        });
    });
    g.on_seen(|y, h, cols, tall| {
        with(|s, ui| {
            s.skies.screen = (y, h, usize::try_from(cols).unwrap_or(1).max(1), tall);
            list(s, ui, false);
        });
    });
    g.on_pick(|id| {
        with(|s, ui| pick(s, ui, i64::from(id)));
    });
    let w = ui.as_weak();
    g.on_file(move || {
        if let Some(ui) = w.upgrade() {
            editor::add_skies(&ui);
        }
        with(close);
    });
}

/// The photos that may be offered: none from the private place, also while that's open.
fn offered(
    seen: &[Item],
    private: &private_place::Private,
    roots: &HashMap<String, PathBuf>,
) -> Vec<One> {
    let mut all: Vec<One> = (private.outside(seen).iter())
        .filter(|i| !i.video && !private.ids.contains(&i.id))
        .filter_map(|i| {
            Some(One {
                id: i.id,
                file: roots.get(&i.account)?.join(&i.path),
                when: i.when,
                size: i.size,
            })
        })
        .collect();
    all.sort_by_key(|o| std::cmp::Reverse(o.when));
    all
}

fn open(s: &mut State, ui: &PhotosWindow) {
    let g = ui.global::<Q>();
    if !ui.get_editing() {
        return;
    }
    s.skies = Page {
        all: offered(&s.all, &s.private, &s.roots),
        ..Page::default()
    };
    g.set_tiles(s.skies.page.clone().into());
    g.set_every(false);
    g.set_problem("".into());
    g.set_busy(0);
    g.set_looking(true);
    g.set_count(0);
    g.set_on(true);
    let opened = OPENED.fetch_add(1, Ordering::Relaxed) + 1;
    look(s.skies.all.clone(), opened);
}

pub(super) fn close(s: &mut State, ui: &PhotosWindow) {
    OPENED.fetch_add(1, Ordering::Relaxed);
    let g = ui.global::<Q>();
    g.set_on(false);
    g.set_busy(0);
    g.set_tiles(ModelRc::default());
    s.skies = Page::default();
}

/// Which photo is at place `n` of the list.
fn at(p: &Page, n: usize) -> Option<&One> {
    if p.every {
        p.all.get(n)
    } else {
        p.all.get(*p.with.get(n)?)
    }
}

/// The part of the list that's on screen. `new`: it's another list, or a longer one.
fn list(s: &mut State, ui: &PhotosWindow, new: bool) {
    let g = ui.global::<Q>();
    let p = &mut s.skies;
    let n = if p.every { p.all.len() } else { p.with.len() };
    g.set_count(n as i32);
    let (y, h, cols, tall) = p.screen;
    if tall < 1.0 {
        return;
    }
    let row = |v: f32| (v / tall).floor().max(0.0) as usize * cols;
    let first = row(y).min(n.saturating_sub(1) / cols * cols);
    let of = row(y - h).min(n)..(row(y + 2.0 * h) + cols).min(n);
    let month = at(p, first).map(|o| {
        let d = local_time(o.when);
        words::month_year(d.month0(), d.year())
    });
    g.set_month(month.unwrap_or_default().into());
    if !new && p.shown == of {
        return;
    }
    let tiles: Vec<SkyTile> = of
        .clone()
        .filter_map(|n| {
            let o = at(p, n)?;
            Some(SkyTile {
                id: o.id as i32,
                n: n as i32,
                img: Image::default(),
                loaded: false,
            })
        })
        .collect();
    p.near = tiles.iter().map(|t| i64::from(t.id)).collect();
    p.shown = of;
    p.page.set_vec(tiles);
    pictures(s, ui);
}

/// Puts the pictures that are there on the page, and asks for the others.
pub(super) fn pictures(s: &mut State, ui: &PhotosWindow) {
    if !ui.global::<Q>().get_on() {
        return;
    }
    let mut wanted = Vec::new();
    for i in 0..s.skies.page.row_count() {
        let Some(mut t) = s.skies.page.row_data(i) else {
            continue;
        };
        let id = i64::from(t.id);
        if t.loaded {
            continue;
        }
        if let Some(img) = s.images.get(&id) {
            (t.img, t.loaded) = (img.clone(), true);
            s.skies.page.set_row_data(i, t);
        } else if s.asked.insert(id)
            && let Some(o) = at(&s.skies, t.n as usize)
        {
            wanted.push((id, o.file.clone()));
        }
    }
    if !wanted.is_empty() {
        ask_for(s, wanted);
    }
}

fn pick(s: &mut State, ui: &PhotosWindow, id: i64) {
    let g = ui.global::<Q>();
    let Some(o) = s.skies.all.iter().find(|o| o.id == id).cloned() else {
        return;
    };
    if g.get_busy() != 0 {
        return;
    }
    g.set_busy(id as i32);
    g.set_problem("".into());
    let opened = OPENED.load(Ordering::Relaxed);
    editor::keep_sky(ui, o.file, move |ui, why| {
        if OPENED.load(Ordering::Relaxed) != opened {
            return false;
        }
        with(|s, _| match why {
            None => close(s, ui),
            Some(why) => {
                let g = ui.global::<Q>();
                g.set_busy(0);
                g.set_problem(why.into());
            }
        });
        true
    });
}

/// Finds those with enough clear sky, the newest first. What it found out is kept for the next time.
fn look(all: Vec<One>, opened: u64) {
    std::thread::spawn(move || {
        let on = || OPENED.load(Ordering::Relaxed) == opened;
        let file = drivedeck_core::core::cache_home().join("drivedeck-photos/with-a-sky");
        let known = Known::read(&file);
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 6));
        let finder = sky::Finder::quick().ok();
        let (next, done) = (AtomicU64::new(0), Mutex::new(Found::default()));
        std::thread::scope(|t| {
            for _ in 0..threads {
                t.spawn(|| {
                    crate::people::stand_back();
                    let th = Thumbnailer::build(&thumbs::cache_dir());
                    while on() {
                        let n = next.fetch_add(1, Ordering::Relaxed) as usize;
                        let Some(o) = all.get(n) else { break };
                        let key = key(o);
                        let is = known.0.get(&key).copied().or_else(|| {
                            let finder = finder.as_ref()?;
                            let img = small(&th, &o.file)?;
                            let is = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                has_sky(&img, finder)
                            }));
                            Some(is.unwrap_or(false))
                        });
                        let mut d = done.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(tell) = d.put(n, key, is) {
                            drop(d);
                            found(tell, opened);
                        }
                    }
                });
            }
        });
        let mut d = done.into_inner().unwrap_or_else(|e| e.into_inner());
        found(std::mem::take(&mut d.new), opened);
        // (those of photos that are gone stay out; one that was closed early keeps the old ones, too)
        let mut keep = if on() { Known::default() } else { known };
        keep.0.extend(d.known);
        keep.write(&file);
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                if OPENED.load(Ordering::Relaxed) == opened {
                    ui.global::<Q>().set_looking(false);
                }
            });
        });
    });
}

/// More with a sky: they go at the end, so that nothing moves under the hand.
fn found(new: Vec<usize>, opened: u64) {
    if new.is_empty() {
        return;
    }
    let _ = slint::invoke_from_event_loop(move || {
        with(|s, ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            s.skies.with.extend(new);
            if !s.skies.every {
                list(s, ui, false);
            }
        });
    });
}

/// What the threads found so far.
struct Found {
    /// By place in the list, those that were seen to but not told yet: they're told in order.
    waiting: std::collections::BTreeMap<usize, bool>,
    next: usize,
    new: Vec<usize>,
    told: std::time::Instant,
    known: HashMap<u64, bool>,
}

impl Default for Found {
    fn default() -> Self {
        Found {
            waiting: Default::default(),
            next: 0,
            new: Vec::new(),
            told: std::time::Instant::now(),
            known: HashMap::new(),
        }
    }
}

impl Found {
    /// `is`: None when it couldn't be looked at just now. Some more to tell, now and then.
    fn put(&mut self, n: usize, key: u64, is: Option<bool>) -> Option<Vec<usize>> {
        if let Some(is) = is {
            self.known.insert(key, is);
        }
        self.waiting.insert(n, is == Some(true));
        while let Some(is) = self.waiting.remove(&self.next) {
            if is {
                self.new.push(self.next);
            }
            self.next += 1;
        }
        let long = self.told.elapsed() > std::time::Duration::from_millis(250);
        (long && !self.new.is_empty()).then(|| {
            self.told = std::time::Instant::now();
            std::mem::take(&mut self.new)
        })
    }
}

/// The small picture of a photo: of one that's only online, only if it's here already.
fn small(th: &Thumbnailer, file: &Path) -> Option<image::RgbImage> {
    let at = if file.exists() {
        thumbs::large(th, file)?
    } else {
        crate::online::preview_kept(&crate::online::far(file)?)?
    };
    Some(image::open(at).ok()?.into_rgb8())
}

fn has_sky(img: &image::RgbImage, finder: &sky::Finder) -> bool {
    let at = finder.find(img);
    at.is_some_and(|w| sky::only_sky(img, &w).is_some())
}

/// Which photos have a sky and which don't, by a number made of what they are (no names).
#[derive(Default)]
struct Known(HashMap<u64, bool>);

fn key(o: &One) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (o.file.as_os_str(), o.size, o.when).hash(&mut h);
    h.finish()
}

impl Known {
    const LONG: usize = 9;

    fn read(file: &Path) -> Known {
        let all = std::fs::read(file).unwrap_or_default();
        let (all, _) = all.as_chunks::<{ Self::LONG }>();
        let one = |b: &[u8; Self::LONG]| {
            let k = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
            (u64::from_le_bytes(k), b[8] == 1)
        };
        Known(all.iter().map(one).collect())
    }

    fn write(&self, file: &Path) {
        let mut out = Vec::with_capacity(self.0.len() * Self::LONG);
        for (k, is) in &self.0 {
            out.extend(k.to_le_bytes());
            out.push(u8::from(*is));
        }
        let new = file.with_extension("new");
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(&new, out).is_ok() {
            let _ = std::fs::rename(&new, file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_found_comes_in_the_order_of_the_photos() {
        let mut f = Found::default();
        let long_ago = std::time::Duration::from_secs(2);
        f.told = std::time::Instant::now().checked_sub(long_ago).unwrap();
        assert_eq!(f.put(1, 11, Some(true)), None, "the first one isn't done");
        assert_eq!(f.put(2, 12, None), None);
        assert_eq!(f.put(0, 10, Some(true)), Some(vec![0, 1]));
        assert_eq!(f.put(3, 13, Some(true)), None, "not again right away");
        assert_eq!(f.new, [3]);
        assert_eq!(f.known.len(), 3, "one that couldn't be read is tried again");
    }

    #[test]
    fn nothing_private_is_offered() {
        let item = |id: i64, video| Item {
            id,
            account: "a".into(),
            path: format!("{id}.jpg"),
            video,
            when: id,
            ..Item::default()
        };
        let roots = HashMap::from([("a".into(), PathBuf::from("/p"))]);
        let ids = |seen: &[Item], p: &private_place::Private| {
            let all = offered(seen, p, &roots);
            all.iter().map(|o| o.id).collect::<Vec<_>>()
        };
        let (others, inside) = (
            [item(1, false), item(2, false), item(3, true)],
            [item(9, false)],
        );
        let mut p = private_place::Private::default();
        p.ids.insert(9);
        assert_eq!(ids(&others, &p), [2, 1]);
        // (even if one of them slipped into what's seen)
        assert_eq!(ids(&[&others[..], &inside[..]].concat(), &p), [2, 1]);
        // the private place is open: what's seen is what's in it
        p.for_a_test(others.to_vec());
        assert_eq!(ids(&inside, &p), [2, 1]);
    }

    #[test]
    fn what_was_found_out_is_kept() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a/with");
        assert!(Known::read(&file).0.is_empty());
        let k = Known(HashMap::from([(5, true), (u64::MAX, false)]));
        k.write(&file);
        assert_eq!(Known::read(&file).0, k.0);
        std::fs::write(&file, b"half").unwrap();
        assert!(Known::read(&file).0.is_empty());
        let one = |name: &str, size| One {
            id: 1,
            file: name.into(),
            when: 3,
            size,
        };
        assert_eq!(key(&one("/a", 2)), key(&one("/a", 2)));
        assert_ne!(key(&one("/a", 2)), key(&one("/a", 4)));
        assert_ne!(key(&one("/a", 2)), key(&one("/b", 2)));
    }
}
