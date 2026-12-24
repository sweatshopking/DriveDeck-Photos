// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Map page: every photo with a location on one map, those close together as one picture.
//! The map is the app's own (src/world.rs), so moving about tells nobody anything. It's drawn
//! bigger than the page and off the window's thread; till the next one is there, the last one is
//! moved and stretched along. Close by, OpenStreetMap's streets go over it, once they're turned on.

use std::time::Duration;

use super::*;
use crate::world::{View, mercator, unmercator};
use drivedeck_core::tr;

/// Pictures closer together than this are one.
const APART: f64 = 74.0;
/// How much bigger than the page the map is drawn, along each side.
const MORE: f64 = 1.5;
/// As close as it goes, in degrees across: about ten kilometres (it has no streets).
const CLOSEST: f64 = 0.1;
/// The same with streets: a few houses.
const CLOSEST_STREETS: f64 = 0.006;
/// From here on there are streets.
const STREETS: f64 = 0.6;
/// How much bigger than the page they're fetched: hardly, as nobody may look there.
const MORE_STREETS: f64 = 1.15;
/// The eye has to rest this long first.
const REST: Duration = Duration::from_millis(250);
/// Goes up when other streets are wanted, or none: what's on its way stops.
static STREETS_FOR: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq)]
struct Eye {
    lat: f64,
    lon: f64,
    /// Degrees across the page.
    across: f64,
}

#[derive(Default)]
pub(super) struct Atlas {
    /// The photos with a location, newest first.
    at: Vec<(i64, f64, f64)>,
    /// Their latitudes as the map has them.
    up: Vec<f64>,
    eye: Option<Eye>,
    size: (f64, f64),
    /// Where the map that's shown was drawn for, and how wide it is on the page.
    drawn: Option<(Eye, f64, f64)>,
    /// All the groups at this closeness, and those on the page now.
    groups: Vec<Group>,
    grouped_at: f64,
    shown: Vec<usize>,
    /// Whose pictures are on the map.
    pub near: HashSet<i64>,
    /// Where the eye was when those were put there.
    put: Option<Eye>,
    busy: bool,
    /// Streets may be fetched: they're turned on, and Photos may go online.
    streets: bool,
    /// What they were last fetched for, and what those that are shown are of.
    streets_asked: Option<(Eye, f64, f64)>,
    streets_drawn: Option<(Eye, f64, f64)>,
    /// The photos of the group that was opened.
    pub inside: HashSet<i64>,
}

#[derive(Debug, PartialEq)]
struct Group {
    lat: f64,
    lon: f64,
    items: Vec<i64>,
}

/// Photos less than `apart` degrees (as the map draws them) from a group's first are in it. The
/// first stays the middle, so groups don't wander while the map moves. `up`: each photo's
/// latitude as the map has it. (A square of the size `apart` holds no more than one first, so
/// there are nine to look at, however many photos.)
fn group(at: &[(i64, f64, f64)], up: &[f64], apart: f64) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    let mut firsts: Vec<(f64, f64)> = Vec::new();
    let mut cells: HashMap<(i32, i32), usize> = HashMap::new();
    // (photos come in runs from one spot: the last one's group is tried first)
    let mut last = 0;
    for (&(id, lat, lon), &y) in at.iter().zip(up) {
        let x = lon;
        let far = |g: usize| (firsts[g].0 - x).abs().max((firsts[g].1 - y).abs());
        if firsts.get(last).is_some() && far(last) < apart / 2.0 {
            out[last].items.push(id);
            continue;
        }
        let (cx, cy) = ((x / apart).floor() as i32, (y / apart).floor() as i32);
        let near = (-1..=1)
            .flat_map(|a| (-1..=1).map(move |b| (cx + a, cy + b)))
            .filter_map(|c| cells.get(&c).copied())
            .map(|g| (g, far(g)))
            .filter(|(_, far)| *far < apart)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((g, _)) = near {
            out[g].items.push(id);
            last = g;
        } else {
            last = out.len();
            cells.insert((cx, cy), last);
            firsts.push((x, y));
            out.push(Group {
                lat,
                lon,
                items: vec![id],
            });
        }
    }
    out
}

/// The way from one longitude to another, the short way round.
fn along(from: f64, to: f64) -> f64 {
    (to - from + 540.0).rem_euclid(360.0) - 180.0
}

/// Keeps it on the world: not past the poles, not further out than all of it.
fn on_the_world(e: Eye, (w, h): (f64, f64), closest: f64) -> Eye {
    let top = mercator(84.0);
    let across = e
        .across
        .clamp(closest, 360f64.min(2.0 * top * w / h.max(1.0)));
    let room = (top - across * h / w.max(1.0) / 2.0).max(0.0);
    Eye {
        lat: unmercator(mercator(e.lat).clamp(-room, room)),
        lon: along(0.0, e.lon),
        across,
    }
}

/// Everything in sight, with some room around it.
fn all_of(at: &[(i64, f64, f64)], (w, h): (f64, f64)) -> Eye {
    let Some(&(_, _, first)) = at.first() else {
        return Eye {
            lat: 20.0,
            lon: 0.0,
            across: 360.0,
        };
    };
    // (measured from the first photo: a library around the date line isn't the whole world)
    let (mut x, mut y) = ((0f64, 0f64), (f64::MAX, f64::MIN));
    for &(_, lat, lon) in at {
        let (a, m) = (along(first, lon), mercator(lat));
        x = (x.0.min(a), x.1.max(a));
        y = (y.0.min(m), y.1.max(m));
    }
    let across = (x.1 - x.0).max((y.1 - y.0) * w / h.max(1.0)) * 1.3;
    Eye {
        lat: unmercator((y.0 + y.1) / 2.0),
        lon: first + (x.0 + x.1) / 2.0,
        across: across.max(1.0),
    }
}

pub(super) fn connect(ui: &PhotosWindow) {
    let m = ui.global::<M>();
    m.on_sized(|w, h| {
        // (told while the page is being made: once that's done)
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(|s, ui| {
                let size = (f64::from(w), f64::from(h));
                if w > 1.0 && h > 1.0 && s.atlas.size != size {
                    s.atlas.size = size;
                    s.atlas.put = None;
                    moved(s, ui);
                }
            });
        });
    });
    m.on_drag(|x, y| {
        with(|s, ui| {
            if let Some(e) = &mut s.atlas.eye {
                let per = e.across / s.atlas.size.0.max(1.0);
                e.lon -= f64::from(x) * per;
                e.lat = unmercator(mercator(e.lat) + f64::from(y) * per);
            }
            moved(s, ui);
        });
    });
    m.on_zoom(|by, x, y| {
        with(|s, ui| zoom(s, ui, f64::from(by), (f64::from(x), f64::from(y))));
    });
    m.on_open(|i| {
        with(|s, ui| {
            let g = s.atlas.shown.get(i as usize);
            let Some(g) = g.and_then(|g| s.atlas.groups.get(*g)) else {
                return;
            };
            s.atlas.inside = g.items.iter().copied().collect();
            s.album = Some(ON_THE_MAP);
            s.person = None;
            s.filter = None;
            from_the_top(s, ui);
        });
    });
    m.on_all(|| {
        with(|s, ui| {
            s.atlas.eye = Some(all_of(&s.atlas.at, s.atlas.size));
            moved(s, ui);
        });
    });
    m.on_who(|| {
        std::thread::spawn(|| crate::desktop::open_link(crate::map::WHO));
    });
}

impl Atlas {
    fn closest(&self) -> f64 {
        if self.streets {
            CLOSEST_STREETS
        } else {
            CLOSEST
        }
    }
}

/// Streets were turned on or off, or Photos may go online now, or not any more.
pub(super) fn streets_changed(s: &mut State, ui: &PhotosWindow) {
    s.atlas.streets = s.maps && crate::settings::online();
    if s.view == 5 {
        moved(s, ui);
    }
}

fn zoom(s: &mut State, ui: &PhotosWindow, by: f64, (x, y): (f64, f64)) {
    let (w, h) = s.atlas.size;
    let Some(e) = s.atlas.eye.filter(|_| w > 1.0) else {
        return;
    };
    if by > 1.0 && !s.maps && e.across <= CLOSEST {
        ui.set_note(tr!("For streets, turn on “Show streets on the map” in Options").into());
        ui.set_note_undo(false);
        return;
    }
    // (what's under the pointer stays there)
    let new = on_the_world(
        Eye {
            across: e.across / by.clamp(0.1, 10.0),
            ..e
        },
        (w, h),
        s.atlas.closest(),
    );
    let (a, b) = (e.across / w, new.across / w);
    s.atlas.eye = Some(Eye {
        lat: unmercator(mercator(e.lat) - (y - h / 2.0) * (a - b)),
        lon: e.lon + (x - w / 2.0) * (a - b),
        across: new.across,
    });
    moved(s, ui);
}

/// What it knew of the photos may not be shown any more: nothing, till it has looked again.
pub(super) fn look_afresh(s: &mut State) {
    s.atlas.at.clear();
    s.atlas.up.clear();
    s.atlas.put = None;
    s.atlas.grouped_at = 0.0;
    look(s);
}

/// Opens the page at the place of the photo that's being looked at. `streets`: how close those beside
/// the photo are, when there are any.
pub(super) fn go_to(
    s: &mut State,
    ui: &PhotosWindow,
    (lat, lon): (f64, f64),
    streets: Option<u32>,
) {
    ui.global::<C>().set_on(false);
    s.viewing = None;
    s.view_gen += 1;
    CURRENT.store(s.view_gen, Ordering::Relaxed);
    ui.set_viewing(false);
    ui.set_light(false);
    crate::player::close(ui);
    s.view = 5;
    if s.album.take().is_some() | s.person.take().is_some() {
        apply_filter(s);
    }
    let wide = match s.atlas.size.0 {
        // (never opened: as wide as the window)
        w if w <= 1.0 => f64::from(ui.get_win_w()),
        w => w,
    };
    let across = streets.map_or(0.3, |z| wide / crate::map::per_degree(z));
    s.atlas.eye = Some(Eye { lat, lon, across });
    look(s);
    super::show(s, ui);
}

/// The page was opened, or the library changed: where the photos are, off the window's thread.
pub(super) fn look(s: &mut State) {
    s.atlas.streets = s.maps && crate::settings::online();
    // (looked again meanwhile: only the last one counts)
    static LOOKS: AtomicU64 = AtomicU64::new(0);
    let look = LOOKS.fetch_add(1, Ordering::AcqRel) + 1;
    let all: Vec<i64> = s.all.iter().map(|i| i.id).collect();
    std::thread::spawn(move || {
        let Ok(lib) = Library::open(&library_file()) else {
            return;
        };
        let at = lib.coordinates().unwrap_or_default();
        let real = |(lat, lon): &(f64, f64)| lat.abs() <= 90.0 && lon.abs() <= 180.0;
        let at: Vec<(i64, f64, f64)> = all
            .into_iter()
            .filter_map(|id| at.get(&id).filter(|p| real(p)).map(|p| (id, p.0, p.1)))
            .collect();
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if LOOKS.load(Ordering::Acquire) != look {
                    return;
                }
                ui.global::<M>().set_empty(at.is_empty());
                if s.atlas.at != at {
                    s.atlas.up = at.iter().map(|a| mercator(a.1)).collect();
                    s.atlas.at = at;
                    s.atlas.grouped_at = 0.0;
                    s.atlas.put = None;
                }
                moved(s, ui);
            });
        });
    });
}

/// The eye moved: the map and the pictures go along, and a new map is drawn when it's time.
fn moved(s: &mut State, ui: &PhotosWindow) {
    let a = &mut s.atlas;
    let (w, h) = a.size;
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    if a.eye.is_none() && !a.at.is_empty() {
        a.eye = Some(all_of(&a.at, a.size));
    }
    let e = a.eye.unwrap_or_else(|| all_of(&[], (w, h)));
    let e = on_the_world(e, (w, h), a.closest());
    if a.eye.is_some() {
        a.eye = Some(e);
    }
    let per = w / e.across;
    place_map(a, e, ui);
    // the pictures: anew when it's closer or further, or too far from where they were put
    let m = ui.global::<M>();
    let shift = |p: Eye| {
        (
            along(e.lon, p.lon) * per,
            (mercator(e.lat) - mercator(p.lat)) * per,
        )
    };
    let near = a.put.filter(|p| {
        let (x, y) = shift(*p);
        p.across == e.across && x.abs() < w * 0.2 && y.abs() < h * 0.2
    });
    if let Some(p) = near {
        let (x, y) = shift(p);
        m.set_dx(x as f32);
        m.set_dy(y as f32);
    } else {
        show(s, ui);
    }
    draw(s, ui);
    streets(s, ui, e);
}

/// Shows the streets that are there where they belong, and asks for others when it's time.
fn streets(s: &mut State, ui: &PhotosWindow, e: Eye) {
    let m = ui.global::<M>();
    let a = &mut s.atlas;
    if !a.streets || e.across > STREETS {
        STREETS_FOR.fetch_add(1, Ordering::AcqRel);
        (a.streets_asked, a.streets_drawn) = (None, None);
        m.set_streets_on(false);
        m.set_streets(Image::default());
        return;
    }
    place_streets(a, e, ui);
    let (w, h) = a.size;
    let does = a.streets_asked.is_some_and(|(of, wide, high)| {
        let per = w / e.across;
        let (x, y) = (
            along(e.lon, of.lon) * per,
            (mercator(e.lat) - mercator(of.lat)) * per,
        );
        of.across == e.across && x.abs() * 2.0 <= wide - w + 1.0 && y.abs() * 2.0 <= high - h + 1.0
    });
    if does {
        return;
    }
    let turn = STREETS_FOR.fetch_add(1, Ordering::AcqRel) + 1;
    a.streets_asked = None;
    slint::Timer::single_shot(REST, move || {
        with(|s, _| {
            if s.view == 5 && STREETS_FOR.load(Ordering::Acquire) == turn {
                fetch_streets(s, e, turn);
            }
        });
    });
}

fn fetch_streets(s: &mut State, e: Eye, turn: u64) {
    let (w, h) = s.atlas.size;
    let (wide, high) = (w * MORE_STREETS, h * MORE_STREETS);
    s.atlas.streets_asked = Some((e, wide, high));
    let per = w / e.across;
    let z = crate::map::level(per);
    // (so many dots of the tiles for one of the page)
    let k = crate::map::per_degree(z) / per;
    let size = ((wide * k).round() as u32, (high * k).round() as u32);
    std::thread::spawn(move || {
        let on = || STREETS_FOR.load(Ordering::Acquire) == turn;
        crate::map::streets((e.lat, e.lon), z, size, &on, &mut |img| {
            let img = pixels(img);
            let _ = slint::invoke_from_event_loop(move || {
                with(|s, ui| {
                    // (another page: the rest isn't looked at)
                    if s.view != 5 {
                        STREETS_FOR.fetch_add(1, Ordering::AcqRel);
                        s.atlas.streets_asked = None;
                    }
                    if STREETS_FOR.load(Ordering::Acquire) != turn {
                        return;
                    }
                    let m = ui.global::<M>();
                    m.set_streets(Image::from_rgba8(img));
                    m.set_streets_on(true);
                    s.atlas.streets_drawn = Some((e, wide, high));
                    place_streets(&s.atlas, s.atlas.eye.unwrap_or(e), ui);
                });
            });
        });
    });
}

fn place_streets(a: &Atlas, e: Eye, ui: &PhotosWindow) {
    if let Some(drawn) = a.streets_drawn {
        let (x, y, w, h, _) = place(a.size, e, drawn);
        let m = ui.global::<M>();
        m.set_sx(x as f32);
        m.set_sy(y as f32);
        m.set_sw(w as f32);
        m.set_sh(h as f32);
    }
}

/// Where on the page something drawn for another eye goes now: left, top, how wide and high, and
/// how much it's stretched.
fn place(
    (w, h): (f64, f64),
    e: Eye,
    (of, wide, high): (Eye, f64, f64),
) -> (f64, f64, f64, f64, f64) {
    let per = w / e.across;
    let k = of.across / e.across;
    let (dw, dh) = (wide * k, high * k);
    let x = w / 2.0 + along(e.lon, of.lon) * per - dw / 2.0;
    let y = h / 2.0 + (mercator(e.lat) - mercator(of.lat)) * per - dh / 2.0;
    (x, y, dw, dh, k)
}

/// Puts the map that's there where it belongs now.
fn place_map(a: &Atlas, e: Eye, ui: &PhotosWindow) {
    let Some(drawn) = a.drawn else {
        return;
    };
    let (x, y, dw, dh, k) = place(a.size, e, drawn);
    let m = ui.global::<M>();
    m.set_x(x as f32);
    m.set_y(y as f32);
    m.set_w(dw as f32);
    m.set_h(dh as f32);
    m.set_k(k as f32);
}

/// The pictures on the page (and just beside it).
pub(super) fn show(s: &mut State, ui: &PhotosWindow) {
    let (w, h) = s.atlas.size;
    let m = ui.global::<M>();
    let Some(e) = s.atlas.eye.filter(|_| w > 1.0) else {
        m.set_spots(ModelRc::default());
        return;
    };
    let per = w / e.across;
    let apart = APART / per;
    if s.atlas.grouped_at != apart {
        s.atlas.groups = group(&s.atlas.at, &s.atlas.up, apart);
        s.atlas.grouped_at = apart;
    }
    let (mut shown, mut spots, mut wanted) = (Vec::new(), Vec::new(), Vec::new());
    for (n, g) in s.atlas.groups.iter().enumerate() {
        let x = w / 2.0 + along(e.lon, g.lon) * per;
        let y = h / 2.0 + (mercator(e.lat) - mercator(g.lat)) * per;
        if (x - w / 2.0).abs() > w * 0.75 || (y - h / 2.0).abs() > h * 0.75 {
            continue;
        }
        let id = g.items[0];
        let img = s.images.get(&id).cloned();
        if img.is_none() && !s.asked.contains(&id) {
            wanted.push(id);
        }
        shown.push(n);
        spots.push(Pinned {
            x: x as f32,
            y: y as f32,
            loaded: img.is_some(),
            img: img.unwrap_or_default(),
            count: match g.items.len() {
                1 => String::new(),
                n if n >= 10_000 => format!("{}k", n / 1000),
                n => n.to_string(),
            }
            .into(),
        });
    }
    s.atlas.near = shown.iter().map(|n| s.atlas.groups[*n].items[0]).collect();
    s.atlas.shown = shown;
    s.atlas.put = Some(e);
    m.set_dx(0.0);
    m.set_dy(0.0);
    // (the same ones are left as they are)
    let now = m.get_spots();
    if now.row_count() != spots.len() || !now.iter().eq(spots.iter().cloned()) {
        m.set_spots(ModelRc::new(VecModel::from(spots)));
    }
    if wanted.is_empty() {
        return;
    }
    let wanted: HashSet<i64> = wanted.into_iter().collect();
    let files: Vec<(i64, PathBuf)> = s
        .all
        .iter()
        .filter(|i| wanted.contains(&i.id))
        .filter_map(|i| Some((i.id, s.roots.get(&i.account)?.join(&i.path))))
        .collect();
    s.asked.extend(files.iter().map(|f| f.0));
    ask_for(s, files);
}

/// Draws the map for where the eye is now, unless the one that's there still does. One at a time:
/// the next begins when the last is done.
fn draw(s: &mut State, ui: &PhotosWindow) {
    let (w, h) = s.atlas.size;
    let e = s
        .atlas
        .eye
        .unwrap_or_else(|| on_the_world(all_of(&[], (w, h)), (w, h), CLOSEST));
    let does = s.atlas.drawn.is_some_and(|(of, wide, high)| {
        let per = w / e.across;
        let (x, y) = (
            along(e.lon, of.lon) * per,
            (mercator(e.lat) - mercator(of.lat)) * per,
        );
        // (redrawn while there's still some map left beside the page)
        of.across == e.across
            && wide >= w * MORE - 1.0
            && high >= h * MORE - 1.0
            && x.abs() < w * (MORE - 1.0) / 3.0
            && y.abs() < h * (MORE - 1.0) / 3.0
    });
    if does || s.atlas.busy {
        return;
    }
    s.atlas.busy = true;
    let sharp = f64::from(ui.window().scale_factor()).clamp(1.0, 2.0);
    let (wide, high) = (w * MORE, h * MORE);
    let view = View {
        lat: e.lat,
        lon: e.lon,
        km: e.across * 111.2 * e.lat.to_radians().cos(),
        across: e.across * MORE,
        w: (wide * sharp) as u32,
        h: (high * sharp) as u32,
    };
    std::thread::spawn(move || {
        let map = crate::world::render(view);
        let places = if e.across < 4.0 {
            crate::places::Places::open()
        } else {
            crate::places::Places::towns()
        };
        let towns = places
            .map(|mut p| crate::world::names(&mut p, view, sharp as f32))
            .unwrap_or_default();
        let map = map.map(|m| pixels(&m));
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                s.atlas.busy = false;
                let Some(map) = map else { return };
                let m = ui.global::<M>();
                m.set_map(Image::from_rgba8(map));
                let towns: Vec<Town> = towns
                    .into_iter()
                    .map(|t| Town {
                        x: t.x / sharp as f32,
                        y: t.y / sharp as f32,
                        name: t.name.into(),
                    })
                    .collect();
                m.set_towns(ModelRc::new(VecModel::from(towns)));
                s.atlas.drawn = Some((e, wide, high));
                place_map(&s.atlas, s.atlas.eye.unwrap_or(e), ui);
                if s.view == 5 {
                    draw(s, ui);
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_photos_are_one_and_every_photo_is_somewhere() {
        let at = [
            (1, 47.62, -122.37),
            (2, 47.63, -122.38),
            (3, 39.74, -104.99),
            (4, 47.62, -122.37),
        ];
        let group = |at: &[(i64, f64, f64)], apart| {
            let up: Vec<f64> = at.iter().map(|a| mercator(a.1)).collect();
            super::group(at, &up, apart)
        };
        let far = group(&at, 1.0);
        assert_eq!(far.len(), 2);
        assert_eq!(far[0].items, [1, 2, 4]);
        assert_eq!(group(&at, 0.001).len(), 3, "the same spot stays one");
        assert_eq!(group(&at, 90.0).len(), 1);
        // no two pictures over each other, whatever the photos
        let many: Vec<(i64, f64, f64)> = (0..3000)
            .map(|i| {
                (
                    i,
                    (i * 37 % 1200) as f64 / 10.0 - 60.0,
                    (i * 91 % 3600) as f64 / 10.0 - 180.0,
                )
            })
            .collect();
        let g = group(&many, 7.0);
        assert_eq!(g.iter().map(|g| g.items.len()).sum::<usize>(), 3000);
        for (i, a) in g.iter().enumerate() {
            for b in &g[..i] {
                let y = (mercator(a.lat) - mercator(b.lat)).abs();
                assert!((a.lon - b.lon).abs().max(y) >= 7.0);
            }
        }
    }

    #[test]
    fn the_eye_stays_on_the_world_and_sees_all_photos() {
        let size = (1600.0, 860.0);
        let out = on_the_world(
            Eye {
                lat: 89.0,
                lon: 190.0,
                across: 9999.0,
            },
            size,
            CLOSEST,
        );
        assert!(out.across <= 360.0 && out.lat < 84.0);
        assert!((out.lon + 170.0).abs() < 1e-9);
        // Fiji, on both sides of the date line: not the whole world
        let e = all_of(&[(1, -17.0, 179.0), (2, -17.5, -179.0)], size);
        assert!(e.across < 5.0, "{e:?}");
        assert!((along(180.0, e.lon)).abs() < 0.1);
        assert_eq!(all_of(&[], size).across, 360.0);
        // (without streets there's nothing to see closer by)
        let close = Eye { across: 0.0, ..e };
        assert_eq!(on_the_world(close, size, CLOSEST).across, CLOSEST);
        let streets = on_the_world(close, size, CLOSEST_STREETS).across;
        assert!(streets < 0.01 && crate::map::level(size.0 / streets) <= 19);
    }
}
