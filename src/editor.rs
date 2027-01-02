// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The editor's screen: what's being done to the open photo, every step of it, and the preview,
//! drawn on a thread of its own from a copy that's as big as the window needs.

use drivedeck_core::tr;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use image::RgbaImage;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::app::{E, FilterTile, PhotosWindow};
use crate::engine::backdrop::{self, Blur, Front};
use crate::engine::develop::{self, Balance, Develop, Photo, Ready};
use crate::engine::edit::{self, Crop, Edit, Filter, Light, Mark, Pen};
use crate::engine::eraser::{self, Eraser, Patch};
use crate::engine::framing::{self, Eyes, Shape};
use crate::engine::sky::{self, NewSky, Sky, Where};
use crate::engine::strong;
use crate::engine::{fetch, file_types, save, thumbs};

/// The preview's longer side.
const SIDE: u32 = 1920;

/// What to draw next: only the latest matters.
struct Job {
    photo: Arc<RgbaImage>,
    /// What it's developed from, when that's what the edit says.
    raw: Option<Arc<Photo>>,
    edit: Edit,
    /// Painted over to be taken out, not yet done.
    picked: Vec<Mark>,
    opened: u64,
}

static NEXT: (Mutex<Option<Job>>, Condvar) = (Mutex::new(None), Condvar::new());
static OPENED: AtomicU64 = AtomicU64::new(0);

/// The open photo at its full size, in its own colours, for what's taken out of it.
type Full = (Arc<RgbaImage>, Option<Vec<u8>>);
/// Kept from one time to the next, for as long as that photo is open.
static FULL: Mutex<Option<(WhichFull, Full)>> = Mutex::new(None);

/// Which photo that was opened, and its noise and lens when it's a RAW that's developed.
type WhichFull = (u64, Option<(u32, u32, bool)>);
static ERASER: Mutex<Option<Arc<Eraser>>> = Mutex::new(None);
static EYES: Mutex<Option<Arc<Eyes>>> = Mutex::new(None);
static SKIES: Mutex<Option<Arc<sky::Finder>>> = Mutex::new(None);

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How a photo looks, for other ones: its light, and its filter.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub light: Light,
    pub filter: Filter,
    pub filter_less: f32,
}

static LOOK: Mutex<Option<Look>> = Mutex::new(None);

/// The look that was copied last, for as long as Photos is open.
pub fn copied() -> Option<Look> {
    *locked(&LOOK)
}

impl Look {
    fn of(e: &Edit) -> Option<Self> {
        let on = e.filter != Filter::None && e.filter_less < 0.995;
        let look = Look {
            light: e.light,
            filter: if on { e.filter } else { Filter::None },
            filter_less: if on { e.filter_less } else { 0.0 },
        };
        (look != Look::default()).then_some(look)
    }
}

struct Editing {
    path: PathBuf,
    /// The photo, upright and small enough to be quick; None until it's read.
    photo: Option<Arc<RgbaImage>>,
    /// Its full size.
    size: (u32, u32),
    edit: Edit,
    /// Every state so far, and which of them is the current one.
    past: Vec<Edit>,
    at: usize,
    /// The crop when a corner was grabbed.
    grabbed: Crop,
    aspect: i32,
    tall: bool,
    light: Rc<VecModel<f32>>,
    picked: Vec<Mark>,
    /// What the suggestions for the crop are about; they're made anew when it's another.
    framed: Option<Frame>,
    /// What the suggestions are.
    ideas: Vec<(Shape, Crop)>,
    /// The photo's own colour profile.
    icc: Option<Vec<u8>>,
    /// The photo as the camera has it (`photo`, `size`, and `icc` are that, or the developed RAW).
    camera: Option<Base>,
    /// The RAW, once it's been read, and what it looks like before anything is done to it: with the lens as it is, and put
    /// right.
    raw: Option<(Arc<Photo>, [Base; 2])>,
    /// Which of them it is now.
    on: Option<bool>,
    /// Where its sky is, once that's been looked for (it may have none), and what was gone from
    /// the photo then.
    sky: Option<(Vec<Arc<Patch>>, Option<Where>)>,
    /// It's being looked for.
    seeking: bool,
    /// Who or what is in front, the same way.
    front: Option<Fronts>,
    seeking_front: bool,
    /// What improves its light, once that's been asked for.
    auto: Option<Light>,
    /// And how it was before that.
    before_auto: Light,
    /// The skies to choose from.
    skies: Vec<PathBuf>,
}

/// What everything is done to: small, and how big the whole one is, and its own colour profile.
type Base = (Arc<RgbaImage>, (u32, u32), Option<Vec<u8>>);

/// What was gone from the photo when it was looked at, and who or what was in front then.
type Fronts = (Vec<Arc<Patch>>, Option<Arc<Front>>);

/// How the photo stands in the frame that's cropped: turned, mirrored, straightened, and what's
/// gone from it.
type Frame = (u8, bool, f32, Vec<Arc<Patch>>);

thread_local!(static NOW: RefCell<Option<Editing>> = const { RefCell::new(None) });

fn with(ui: &PhotosWindow, f: impl FnOnce(&mut Editing)) {
    NOW.with(|n| {
        if let Some(e) = n.borrow_mut().as_mut() {
            f(e);
            stand_on(e);
            show(e, ui);
            suggest(e, ui);
            look_for_sky(e, ui);
            look_for_front(e, ui);
        }
    });
}

/// Changes something: `done` when the hand let go, which makes it a step to undo.
fn change(ui: &PhotosWindow, done: bool, f: impl FnOnce(&mut Editing)) {
    with(ui, |e| {
        f(e);
        if done {
            step(e);
        }
    });
}

/// The picture everything is done to goes with the edit, also when a step is undone: the camera's own, or the RAW's.
fn stand_on(e: &mut Editing) {
    let on = e.edit.raw.map(|d| d.lens);
    if on == e.on {
        return;
    }
    let base = match (on, &e.raw) {
        (Some(lens), Some((_, two))) => Some(two[usize::from(lens)].clone()),
        (Some(_), None) => return,
        (None, _) => e.camera.clone(),
    };
    let Some((photo, size, icc)) = base else {
        return;
    };
    // (what was painted over, to be taken out, would be beside it)
    if other_shape(size, e.size) {
        e.picked.clear();
    }
    (e.photo, e.size, e.icc, e.on) = (Some(photo), size, icc, on);
    // (what was seen in the other one is a little beside it here)
    (e.framed, e.sky, e.front, e.auto) = (None, None, None, None);
}

fn step(e: &mut Editing) {
    if e.past[e.at] != e.edit {
        e.past.truncate(e.at + 1);
        e.past.push(e.edit.clone());
        e.at += 1;
    }
}

impl Editing {
    /// Width by height the crop has to keep, in parts of the frame. None: any shape.
    fn ratio(&self) -> Option<f32> {
        let (w, h) = self.edit.turned(self.size);
        let (w, h) = (w as f32, h as f32);
        let r = match self.aspect {
            1 => return Some(1.0),
            2 => 1.0,
            3 => 4.0 / 3.0,
            4 => 1.5,
            5 => 16.0 / 9.0,
            6 => 5.0 / 4.0,
            _ => return None,
        };
        Some(if self.tall { 1.0 / r } else { r } * h / w)
    }

    /// The light is what "Improve it for me" made it.
    fn improved(&self) -> bool {
        self.auto.is_some_and(|a| {
            let as_auto = Light {
                sharpness: a.sharpness,
                vignette: a.vignette,
                ..self.edit.light
            };
            a == as_auto && a != Light::default()
        })
    }

    /// Makes it that, or as it was before when it's that already.
    fn improve(&mut self, to: Light) {
        let now = self.edit.light;
        let to = if self.improved() {
            self.before_auto
        } else {
            self.before_auto = now;
            to
        };
        self.edit.light = Light {
            sharpness: now.sharpness,
            vignette: now.vignette,
            ..to
        };
    }

    /// A point of the picture on screen, in the photo itself.
    fn in_photo(&self, x: f32, y: f32) -> (f32, f32) {
        let c = self.edit.crop;
        self.edit
            .to_photo((c.x + x * c.w, c.y + y * c.h), self.size)
    }
}

fn show(e: &Editing, ui: &PhotosWindow) {
    let g = ui.global::<E>();
    let l = e.edit.light;
    for (i, v) in [
        l.exposure,
        l.contrast,
        l.highlights,
        l.shadows,
        l.warmth,
        l.tint,
        l.saturation,
        l.sharpness,
        l.vignette,
    ]
    .into_iter()
    .enumerate()
    {
        if e.light.row_data(i) != Some(v) {
            e.light.set_row_data(i, v);
        }
    }
    g.set_improved(e.improved());
    g.set_has_look(Look::of(&e.edit).is_some());
    let filter = Filter::ALL.iter().position(|f| *f == e.edit.filter);
    g.set_filter(filter.unwrap_or(0) as i32);
    g.set_filter_amount(1.0 - e.edit.filter_less);
    g.set_straighten(e.edit.straighten);
    let c = e.edit.crop;
    g.set_cx(c.x);
    g.set_cy(c.y);
    g.set_cw(c.w);
    g.set_ch(c.h);
    g.set_aspect(e.aspect);
    g.set_tall(e.tall);
    let (w, h) = e.edit.size(e.size);
    g.set_size(format!("{w} × {h}").into());
    let steps: Vec<slint::SharedString> = e.edit.steps().into_iter().map(Into::into).collect();
    if g.get_steps().iter().ne(steps.iter().cloned()) {
        g.set_steps(ModelRc::new(VecModel::from(steps)));
        g.set_problem("".into());
        g.set_hint("".into());
    }
    let sky = e.edit.sky.as_ref();
    let which = sky.and_then(|s| e.skies.iter().position(|p| *p == s.sky.from));
    g.set_has_sky(sky.is_some());
    g.set_sky(which.map_or(-1, |i| i as i32));
    g.set_sky_light(sky.map_or(0.5, |s| s.light));
    g.set_blur(e.edit.blur.as_ref().map_or(0.0, |b| b.much));
    g.set_can_undo(e.at > 0 || !e.picked.is_empty());
    g.set_picked(!e.picked.is_empty());
    g.set_can_redo(e.at + 1 < e.past.len());
    g.set_has_marks(!e.edit.marks.is_empty());
    let raw = e.edit.raw.unwrap_or_default();
    g.set_raw(e.edit.raw.is_some());
    g.set_white(match raw.balance {
        Balance::Camera => 0,
        Balance::Auto(_) => 1,
        Balance::Daylight => 2,
        Balance::Cloudy => 3,
        Balance::Shade => 4,
        Balance::Lamp => 5,
        Balance::Tube => 6,
        Balance::Spot(_) => 7,
    });
    g.set_noise(raw.noise);
    g.set_colour_noise(raw.colour_noise);
    g.set_lens_on(raw.lens);
    g.set_deep(raw.deep);
    // (a new sky and what's instead of something gone lie on the picture they were made for)
    g.set_raw_held(e.edit.replaces() || e.seeking || e.seeking_front || g.get_erasing());
    let lens = e.raw.as_ref().and_then(|r| r.0.lens()).unwrap_or_default();
    if g.get_lens() != lens {
        g.set_lens(lens.into());
    }
    let Some(photo) = &e.photo else { return };
    let mut edit = e.edit.clone();
    if g.get_comparing() {
        edit = Edit {
            turns: edit.turns,
            mirrored: edit.mirrored,
            straighten: edit.straighten,
            crop: edit.crop,
            ..Edit::default()
        };
    } else if g.get_tool() == 2 {
        // (all of it, with what's cropped away in the dark)
        edit.crop = Crop::ALL;
    }
    *NEXT.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Job {
        photo: photo.clone(),
        raw: e.raw.as_ref().map(|r| r.0.clone()),
        edit,
        picked: if g.get_tool() == 4 && !g.get_comparing() {
            e.picked.clone()
        } else {
            Vec::new()
        },
        opened: OPENED.load(Ordering::Relaxed),
    });
    NEXT.1.notify_one();
}

/// A RAW that's being developed: what was worked out is kept while something after it changes.
struct Developing {
    photo: Arc<Photo>,
    how: Develop,
    ready: Ready,
    /// What it's been lit as, and the result.
    lit: Option<(Edit, RgbaImage)>,
}

impl Developing {
    fn of(kept: &mut Option<Self>, photo: &Arc<Photo>, how: &Develop, edit: &Edit) -> RgbaImage {
        let same = |d: &&mut Self| {
            let now = (how.noise, how.colour_noise, how.lens);
            Arc::ptr_eq(&d.photo, photo) && now == (d.how.noise, d.how.colour_noise, d.how.lens)
        };
        if kept.as_mut().filter(same).is_none() {
            *kept = None;
        }
        let d = kept.get_or_insert_with(|| Developing {
            photo: photo.clone(),
            how: *how,
            ready: photo.ready(how),
            lit: None,
        });
        // (only what the light goes by)
        let by = Edit {
            filter: Filter::None,
            filter_less: 0.0,
            light: Light {
                saturation: 0.0,
                sharpness: 0.0,
                vignette: 0.0,
                ..edit.light
            },
            ..edit.clone()
        };
        if let Some((_, img)) = d.lit.as_ref().filter(|l| l.0 == by) {
            return img.clone();
        }
        let img = edit::to_rgba8(&d.ready.developed(&by));
        d.lit = Some((by, img.clone()));
        img
    }
}

/// Draws previews for as long as the app runs. Light and colour are kept while only the drawing or
/// the shape changes: those then follow the hand without a wait.
fn draw_previews(ui: slint::Weak<PhotosWindow>) {
    let mut kept: Option<(Arc<RgbaImage>, Edit, RgbaImage)> = None;
    let mut dev: Option<Developing> = None;
    loop {
        let job = {
            let mut next = NEXT.0.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(j) = next.take() {
                    break j;
                }
                // (closed: the copies needn't stay in the memory)
                if OPENED.load(Ordering::Relaxed) == 0 {
                    kept = None;
                    dev = None;
                }
                next = NEXT.1.wait(next).unwrap_or_else(|e| e.into_inner());
            }
        };
        let colours = Edit {
            raw: job.edit.raw,
            gone: job.edit.gone.clone(),
            sky: job.edit.sky.clone(),
            blur: job.edit.blur.clone(),
            light: Light {
                vignette: 0.0,
                ..job.edit.light
            },
            filter: job.edit.filter,
            filter_less: job.edit.filter_less,
            ..Edit::default()
        };
        let same = kept
            .as_ref()
            .is_some_and(|(p, e, _)| Arc::ptr_eq(p, &job.photo) && *e == colours);
        if !same {
            let img = match (&job.raw, &colours.raw) {
                (Some(raw), Some(how)) => {
                    let mut img = Developing::of(&mut dev, raw, how, &colours);
                    colours.after_raw().colours(&mut img);
                    img
                }
                _ => {
                    let mut img = (*job.photo).clone();
                    colours.replace(&mut img, true);
                    colours.colours(&mut img);
                    img
                }
            };
            kept = Some((job.photo.clone(), colours, img));
        }
        let Some((_, _, coloured)) = &kept else {
            continue;
        };
        let mut edit = job.edit;
        edit.marks.extend(job.picked);
        let out = edit.finish(coloured.clone());
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            out.as_raw(),
            out.width(),
            out.height(),
        );
        let opened = job.opened;
        let _ = ui.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) == opened {
                ui.global::<E>().set_picture(Image::from_rgba8(buf));
            }
        });
    }
}

/// Starts editing a photo. `shown`: what the viewer has of it, for the moment until it's read.
pub fn open(ui: &PhotosWindow, path: PathBuf, shown: Image) {
    static COUNT: AtomicU64 = AtomicU64::new(1);
    let opened = COUNT.fetch_add(1, Ordering::Relaxed);
    OPENED.store(opened, Ordering::Relaxed);
    let light = Rc::new(VecModel::from(vec![0.0f32; 9]));
    let g = ui.global::<E>();
    g.set_name(
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
    );
    g.set_light(ModelRc::from(light.clone()));
    g.set_filters(ModelRc::default());
    g.set_tool(0);
    g.set_comparing(false);
    g.set_leaving(false);
    g.set_saving(false);
    g.set_ready(false);
    g.set_problem("".into());
    g.set_hint("".into());
    g.set_erasing(false);
    g.set_settling(false);
    g.set_improved(false);
    g.set_ideas(ModelRc::default());
    g.set_lean(0.0);
    g.set_looking(false);
    g.set_sky_seen(0);
    g.set_front_seen(0);
    g.set_can_blur(fetch::has(&fetch::folder(), &backdrop::FILE));
    g.set_can_erase(fetch::has(&fetch::folder(), &eraser::FILES[0]));
    g.set_can_strong(has_strong());
    g.set_can_suggest(framing::ready(&fetch::folder()));
    g.set_can_replace(save::same_kind(&path));
    g.set_can_raw(file_types::is_raw(&path) && develop::there());
    g.set_reading_raw(false);
    g.set_spotting(false);
    let size = shown.size();
    g.set_picture(shown);
    NOW.with(|n| {
        let e = Editing {
            path: path.clone(),
            photo: None,
            size: (size.width.max(1), size.height.max(1)),
            edit: Edit::default(),
            past: vec![Edit::default()],
            at: 0,
            grabbed: Crop::ALL,
            aspect: 0,
            tall: false,
            light,
            picked: Vec::new(),
            framed: None,
            ideas: Vec::new(),
            icc: None,
            camera: None,
            raw: None,
            on: None,
            sky: None,
            seeking: false,
            front: None,
            seeking_front: false,
            auto: None,
            before_auto: Light::default(),
            skies: Vec::new(),
        };
        show(&e, ui);
        *n.borrow_mut() = Some(e);
    });
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let read = thumbs::decode_with_colours(&path).map(|(img, icc)| {
            let img = crate::engine::colours::to_srgb(img, icc.as_deref());
            let size = (img.width(), img.height());
            let small = if img.width().max(img.height()) > SIDE {
                img.resize(SIDE, SIDE, image::imageops::FilterType::Triangle)
            } else {
                img
            };
            let tile = small.resize_to_fill(180, 180, image::imageops::FilterType::Triangle);
            let tiles: Vec<(String, SharedPixelBuffer<Rgba8Pixel>)> = Filter::ALL
                .iter()
                .map(|f| {
                    let e = Edit {
                        filter: *f,
                        ..Edit::default()
                    };
                    let t = e.apply(tile.to_rgba8());
                    (
                        f.name(),
                        SharedPixelBuffer::clone_from_slice(t.as_raw(), t.width(), t.height()),
                    )
                })
                .collect();
            (Arc::new(small.into_rgba8()), size, tiles, icc)
        });
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            let g = ui.global::<E>();
            g.set_ready(true);
            let Some((photo, size, tiles, icc)) = read else {
                g.set_problem(tr!("This photo can't be read, so it can't be edited.").into());
                return;
            };
            g.set_filters(ModelRc::new(VecModel::from(
                tiles
                    .into_iter()
                    .map(|(name, picture)| FilterTile {
                        name: name.into(),
                        picture: Image::from_rgba8(picture),
                    })
                    .collect::<Vec<_>>(),
            )));
            with(&ui, |e| {
                e.camera = Some((photo.clone(), size, icc.clone()));
                e.photo = Some(photo);
                e.size = size;
                e.icc = icc;
            });
        });
    });
}

/// Is there something to lose, or being saved?
pub fn unsaved(ui: &PhotosWindow) -> bool {
    ui.global::<E>().get_saving()
        || NOW.with(|n| n.borrow().as_ref().is_some_and(|e| !e.edit.is_nothing()))
}

/// Ends it, whatever was changed.
pub fn close(ui: &PhotosWindow) {
    OPENED.store(0, Ordering::Relaxed);
    NOW.with(|n| *n.borrow_mut() = None);
    *NEXT.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    NEXT.1.notify_one();
    // (whoever is still at work with one of them has it a moment longer)
    std::thread::spawn(let_go);
    let g = ui.global::<E>();
    g.set_leaving(false);
    g.set_ideas(ModelRc::default());
    g.set_saving(false);
    g.set_picture(Image::default());
    g.set_filters(ModelRc::default());
    ui.invoke_editor_closed();
}

/// Saving didn't work: back to editing, with the reason.
pub fn failed(ui: &PhotosWindow, why: &str) {
    let g = ui.global::<E>();
    g.set_saving(false);
    g.set_problem(why.into());
}

/// Nothing is open: what only an open photo needs leaves the memory.
fn let_go() {
    for clear in [
        || *locked(&FULL) = None,
        || *locked(&ERASER) = None,
        || *locked(&EYES) = None,
        || *locked(&SKIES) = None,
    ] {
        if OPENED.load(Ordering::Relaxed) == 0 {
            clear();
        }
    }
    give_back();
}

/// What was let go goes back to the computer. (The system's library keeps it, hundreds of MB of it.)
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it only looks after the library's own free memory, on any thread
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Is the picture wanted that isn't there now, and has it another shape? Then a crop and drawings would be beside what they
/// were made for. (Some cameras crop their own picture, to 16:9 for example.)
fn in_the_way(e: &Editing) -> bool {
    let (Some((_, (w, h), _)), Some((raw, _))) = (&e.camera, &e.raw) else {
        return false;
    };
    (e.edit.crop != Crop::ALL || !e.edit.marks.is_empty()) && other_shape((*w, *h), raw.size())
}

fn other_shape(a: (u32, u32), b: (u32, u32)) -> bool {
    let shape = |s: (u32, u32)| s.0.max(1) as f32 / s.1.max(1) as f32;
    (shape(a) / shape(b) - 1.0).abs() > 0.02
}

fn shape_held() -> String {
    tr!(
        "First take away the crop and the drawings: the RAW and the camera's picture don't have the same shape."
    )
}

fn raw_held() -> String {
    tr!(
        "First take away what was erased, the new sky, and the blur: they were made for this picture."
    )
}

fn set_raw(ui: &PhotosWindow, done: bool, f: impl FnOnce(&mut Develop)) {
    change(ui, done, |e| {
        if let Some(d) = &mut e.edit.raw {
            f(d);
        }
    });
}

/// The RAW is developed instead of the camera's own picture taken, or not any more.
fn develop_raw(ui: &PhotosWindow) {
    let g = ui.global::<E>();
    if g.get_reading_raw() {
        return;
    }
    if g.get_raw_held() || g.get_erasing() {
        g.set_hint(raw_held().into());
        return;
    }
    g.set_spotting(false);
    let (mut path, mut held) = (None, false);
    change(ui, true, |e| {
        held = in_the_way(e);
        if held {
            return;
        }
        if e.edit.raw.is_some() {
            e.edit.raw = None;
        } else if e.raw.is_some() {
            e.edit.raw = Some(Develop::default());
        } else if e.camera.is_some() {
            path = Some(e.path.clone());
        }
    });
    if held {
        g.set_hint(shape_held().into());
    }
    let Some(path) = path else { return };
    g.set_reading_raw(true);
    g.set_problem("".into());
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let read = std::panic::catch_unwind(|| {
            let photo = Photo::open(&path, Some(SIDE as usize))?;
            let base = |lens: bool| -> Base {
                let how = Develop {
                    lens,
                    ..Develop::default()
                };
                (Arc::new(photo.ready(&how).plain()), photo.size(), None)
            };
            let plain = base(false);
            let right = photo.lens().map_or_else(|| plain.clone(), |_| base(true));
            Some((Arc::new(photo), [plain, right]))
        });
        let read = read.ok().flatten();
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            let g = ui.global::<E>();
            g.set_reading_raw(false);
            let Some(read) = read else {
                g.set_problem(tr!("This RAW can't be developed here.").into());
                return;
            };
            let mut why = None;
            change(&ui, true, |e| {
                e.raw = Some(read);
                // (something may have been put on the camera's picture in the meantime, or is about to be)
                if e.edit.replaces() || g.get_erasing() {
                    why = Some(raw_held());
                } else if in_the_way(e) {
                    why = Some(shape_held());
                } else {
                    e.edit.raw = Some(Develop::default());
                }
            });
            if let Some(why) = why {
                g.set_hint(why.into());
            }
        });
    });
}

/// Counts the whites that were asked for: the last one counts, whichever is found first.
static WHITES: AtomicU64 = AtomicU64::new(0);

/// What's white: worked out from the photo, or from a place in it that somebody says is grey.
fn find_white(ui: &PhotosWindow, spot: Option<(f32, f32)>) {
    let nth = WHITES.fetch_add(1, Ordering::Relaxed) + 1;
    let found = NOW.with(|n| {
        let n = n.borrow();
        let e = n.as_ref()?;
        Some((e.raw.as_ref()?.0.clone(), e.edit.raw?))
    });
    let Some((photo, how)) = found else { return };
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let ready = photo.ready(&Develop {
            noise: 0.0,
            colour_noise: 0.0,
            ..how
        });
        let to = match spot {
            Some((x, y)) => ready.spot(x, y).map(Balance::Spot),
            None => Some(Balance::Auto(ready.auto())),
        };
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened || WHITES.load(Ordering::Relaxed) != nth {
                return;
            }
            let g = ui.global::<E>();
            match to {
                Some(to) => {
                    g.set_spotting(false);
                    set_raw(&ui, true, |d| d.balance = to);
                }
                None => g.set_hint(
                    tr!("That place isn't grey, or it's too bright or too dark. Try another one.")
                        .into(),
                ),
            }
        });
    });
}

/// Takes out what's painted over, on a thread of its own.
fn erase(e: &mut Editing, ui: &PhotosWindow) {
    let g = ui.global::<E>();
    if e.picked.is_empty() || g.get_erasing() {
        return;
    }
    g.set_erasing(true);
    g.set_problem("".into());
    let big = g.get_strong() && g.get_can_strong();
    g.set_erased(if big { 0.0 } else { -1.0 });
    STOP.store(false, Ordering::Release);
    let (path, marks, gone) = (e.path.clone(), e.picked.clone(), e.edit.gone.clone());
    let (raw, of) = (e.edit.raw, e.photo.clone());
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let ui = w.clone();
        // (how far it is; it goes on for as long as the photo is open and nobody stops it)
        let far = move |v: f32| {
            let _ = ui.upgrade_in_event_loop(move |ui| {
                if OPENED.load(Ordering::Relaxed) == opened {
                    ui.global::<E>().set_erased(v);
                }
            });
            OPENED.load(Ordering::Relaxed) == opened && !STOP.load(Ordering::Acquire)
        };
        let far: Option<&(dyn Fn(f32) -> bool + Sync)> = if big { Some(&far) } else { None };
        let work = || erased(&path, raw, opened, &gone, &marks, far);
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err(tr!("That didn't work. Try a smaller part of it.")));
        if big {
            give_back();
        }
        if OPENED.load(Ordering::Relaxed) == 0 {
            let_go();
        }
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            ui.global::<E>().set_erasing(false);
            match done {
                // (undone, or begun anew, to the other picture meanwhile: it isn't for that one)
                Ok(patch) => change(&ui, true, |e| {
                    if same(&e.photo, &of) {
                        e.picked.clear();
                        e.edit.gone.push(Arc::new(patch));
                    }
                }),
                Err(_) if STOP.load(Ordering::Acquire) => {}
                Err(why) => ui.global::<E>().set_problem(why.into()),
            }
        });
    });
}

/// Is it the very same picture?
fn same(a: &Option<Arc<RgbaImage>>, b: &Option<Arc<RgbaImage>>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
}

/// The strong eraser isn't to go on.
static STOP: AtomicBool = AtomicBool::new(false);

/// `far`: with the strong one, and it's told how far that is.
fn erased(
    path: &std::path::Path,
    raw: Option<Develop>,
    opened: u64,
    gone: &[Arc<Patch>],
    marks: &[Mark],
    far: Option<&(dyn Fn(f32) -> bool + Sync)>,
) -> Result<Patch, String> {
    // (the same picture whatever its light)
    let of = |d: Develop| (d.noise.to_bits(), d.colour_noise.to_bits(), d.lens);
    let (full, icc) = {
        let mut kept = locked(&FULL);
        match &*kept {
            Some((o, f)) if *o == (opened, raw.map(of)) => f.clone(),
            _ => {
                *kept = None;
                let full = match &raw {
                    Some(how) => Photo::whole(path).map(|p| (p.ready(how).plain(), None)),
                    None => thumbs::decode_with_colours(path)
                        .map(|(i, icc)| (i.into_rgba8(), icc))
                        .ok_or(tr!("This photo can't be read.")),
                };
                let (img, icc) = full?;
                let full = (Arc::new(img), icc);
                *kept = Some(((opened, raw.map(of)), full.clone()));
                full
            }
        }
    };
    let before = (!gone.is_empty()).then(|| {
        let mut img = (*full).clone();
        for p in gone {
            p.put(&mut img, false);
        }
        img
    });
    let photo = before.as_ref().unwrap_or(&full);
    let icc = icc.as_deref();
    let made = if let Some(far) = far {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seed = now.unwrap_or_default().as_nanos() as u64;
        let wrong = std::cell::RefCell::new(None);
        let made = eraser::erase_with(photo, icc, marks, strong::NAME, |img, hole| {
            let first = quick()
                .map_err(|e| wrong.replace(Some(e)))
                .ok()?
                .fill(img, hole)?;
            // (what's next needs a lot of memory: this one makes room)
            *locked(&ERASER) = None;
            strong::fill(&fetch::folder(), img, &first, hole, seed, far)
                .unwrap_or_else(|e| wrong.replace(Some(e)).and(None))
        });
        if let Some(e) = wrong.take() {
            return Err(e);
        }
        made.filter(|_| far(0.99))
    } else {
        eraser::erase(photo, icc, marks, &*quick()?)
    };
    made.ok_or(tr!("That didn't work. Try a smaller part of it."))
}

/// The quick eraser, opened once.
fn quick() -> Result<Arc<Eraser>, String> {
    let mut kept = locked(&ERASER);
    match &*kept {
        Some(e) => Ok(e.clone()),
        None => Ok(kept
            .insert(Arc::new(Eraser::open(&fetch::folder())?))
            .clone()),
    }
}

fn has_strong() -> bool {
    let dir = fetch::folder();
    strong::FILES.iter().all(|f| fetch::has(&dir, f))
}

/// Something a tool needs is fetched, once: whether it's wanted, and still on its way.
struct Fetching {
    wanted: AtomicBool,
    busy: AtomicBool,
}

impl Fetching {
    const fn new() -> Self {
        Self {
            wanted: AtomicBool::new(false),
            busy: AtomicBool::new(false),
        }
    }

    /// Starts it, or stops it when it's on its way. `far` shows how far it is (below 0: not at it),
    /// `done` that it's there.
    fn turn(
        &'static self,
        ui: &PhotosWindow,
        get: fn(&mut dyn FnMut(f32) -> bool) -> Result<(), String>,
        far: fn(&E, f32),
        done: fn(&PhotosWindow),
    ) {
        if self.busy.swap(true, Ordering::AcqRel) {
            self.wanted.store(false, Ordering::Release);
            return;
        }
        self.wanted.store(true, Ordering::Release);
        far(&ui.global::<E>(), 0.0);
        ui.global::<E>().set_problem("".into());
        let w = ui.as_weak();
        std::thread::spawn(move || {
            let mut said = 0.0;
            let got = get(&mut |v| {
                if v - said >= 0.01 {
                    said = v;
                    let _ = w.upgrade_in_event_loop(move |ui| far(&ui.global::<E>(), v));
                }
                self.wanted.load(Ordering::Acquire)
            });
            self.busy.store(false, Ordering::Release);
            let _ = w.upgrade_in_event_loop(move |ui| {
                far(&ui.global::<E>(), -1.0);
                if let Err(why) = got {
                    ui.global::<E>().set_problem(why.into());
                }
                done(&ui);
            });
        });
    }
}

static GET_ERASER: Fetching = Fetching::new();
static GET_STRONG: Fetching = Fetching::new();
static GET_EYES: Fetching = Fetching::new();
static GET_BLUR: Fetching = Fetching::new();

/// Looks for crops to offer, when the photo stands still in the frame and it's about the crop.
fn suggest(e: &mut Editing, ui: &PhotosWindow) {
    let g = ui.global::<E>();
    if g.get_tool() != 2 || g.get_comparing() || e.past[e.at] != e.edit {
        return;
    }
    let Some(photo) = e.photo.clone() else { return };
    let now = &e.edit;
    let gone = now.gone.clone();
    let frame: Frame = (now.turns, now.mirrored, now.straighten, gone);
    if e.framed.as_ref() == Some(&frame) {
        return;
    }
    e.framed = Some(frame.clone());
    e.ideas.clear();
    g.set_ideas(ModelRc::default());
    g.set_lean(0.0);
    g.set_looking(true);
    let edit = Edit {
        gone: now.gone.clone(),
        turns: now.turns,
        mirrored: now.mirrored,
        straighten: now.straighten,
        ..Edit::default()
    };
    let size = {
        let whole = Edit {
            crop: Crop::ALL,
            ..edit.clone()
        };
        whole.size(e.size)
    };
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let made = std::panic::catch_unwind(|| framings(&photo, &edit, size))
            .unwrap_or_else(|_| (0.0, Vec::new(), Some(tr!("This photo can't be read."))));
        drop(photo);
        if OPENED.load(Ordering::Relaxed) == 0 {
            let_go();
        }
        let _ = w.upgrade_in_event_loop(move |ui| {
            NOW.with(|n| {
                let mut n = n.borrow_mut();
                let Some(e) = n.as_mut() else { return };
                if OPENED.load(Ordering::Relaxed) != opened || e.framed.as_ref() != Some(&frame) {
                    return;
                }
                let g = ui.global::<E>();
                let (lean, ideas, wrong) = made;
                if let Some(why) = wrong {
                    g.set_problem(why.into());
                }
                g.set_looking(false);
                g.set_lean(lean);
                e.ideas = ideas.iter().map(|(s, c, _)| (*s, *c)).collect();
                let tiles: Vec<_> = ideas
                    .into_iter()
                    .map(|(s, _, picture)| FilterTile {
                        name: match s {
                            Shape::AsItIs => tr!("Original"),
                            Shape::FourFive => "4 : 5".into(),
                            Shape::Square => tr!("Square"),
                            Shape::Wide => "16 : 9".into(),
                        }
                        .into(),
                        picture: Image::from_rgba8(picture),
                    })
                    .collect();
                g.set_ideas(ModelRc::new(VecModel::from(tiles)));
            });
        });
    });
}

type Idea = (Shape, Crop, SharedPixelBuffer<Rgba8Pixel>);

/// How far it leans (0: it doesn't), the crops to offer, each with a small picture, and what went
/// wrong with the files that find people, if it did: there are crops without them, too.
fn framings(photo: &RgbaImage, edit: &Edit, size: (u32, u32)) -> (f32, Vec<Idea>, Option<String>) {
    let mut img = photo.clone();
    for p in &edit.gone {
        p.put(&mut img, true);
    }
    let img = image::DynamicImage::ImageRgba8(edit.shape(img)).into_rgb8();
    let grey = |i: &image::RgbImage| image::DynamicImage::ImageRgb8(i.clone()).into_luma8();
    let lean = (edit.straighten == 0.0)
        .then(|| framing::leans(&grey(&img)))
        .flatten()
        .unwrap_or(0.0);
    let dir = fetch::folder();
    let seen = if framing::ready(&dir) {
        let eyes = {
            let mut kept = locked(&EYES);
            match &*kept {
                Some(e) => Ok(e.clone()),
                None => Eyes::open(&dir).map(|e| kept.insert(e.into()).clone()),
            }
        };
        eyes.and_then(|e| e.look(&img))
    } else {
        Ok(Vec::new())
    };
    let (seen, wrong) = match seen {
        Ok(s) => (s, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    let ideas = framing::crops(&seen, &framing::Pull::new(&img), size)
        .into_iter()
        .map(|(s, c)| {
            let (w, h) = (img.width() as f32, img.height() as f32);
            let part = image::imageops::crop_imm(
                &img,
                (c.x * w) as u32,
                (c.y * h) as u32,
                ((c.w * w) as u32).max(1),
                ((c.h * h) as u32).max(1),
            )
            .to_image();
            let k = 180.0 / part.width().max(part.height()) as f32;
            let side = |v: u32| ((v as f32 * k) as u32).max(1);
            let small = image::imageops::thumbnail(&part, side(part.width()), side(part.height()));
            let small = image::DynamicImage::ImageRgb8(small).into_rgba8();
            let (w, h) = small.dimensions();
            (
                s,
                c,
                SharedPixelBuffer::clone_from_slice(small.as_raw(), w, h),
            )
        })
        .collect();
    (lean, ideas, wrong)
}

fn sky_finder() -> Result<Arc<sky::Finder>, String> {
    let mut kept = locked(&SKIES);
    match &*kept {
        Some(f) => Ok(f.clone()),
        None => Ok(kept.insert(Arc::new(sky::Finder::open()?)).clone()),
    }
}

/// Is there a sky in the photo, and where? When it's about the sky, and again when something was
/// taken out: that may have been in front of it.
fn look_for_sky(e: &mut Editing, ui: &PhotosWindow) {
    let g = ui.global::<E>();
    let about = g.get_tool() == 5 || e.edit.sky.is_some();
    let known = e.sky.as_ref().is_some_and(|(g, _)| *g == e.edit.gone);
    if !about || known || e.seeking || e.past[e.at] != e.edit {
        return;
    }
    let Some(photo) = e.photo.clone() else { return };
    e.seeking = true;
    // (a save now would still have the old edge of the new sky)
    g.set_settling(e.edit.sky.is_some() || e.seeking_front && e.edit.blur.is_some());
    if e.sky.is_none() {
        g.set_sky_seen(1);
    }
    let gone = e.edit.gone.clone();
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let found = std::panic::catch_unwind(|| {
            let mut img = (*photo).clone();
            for p in &gone {
                p.put(&mut img, true);
            }
            let img = image::DynamicImage::ImageRgba8(img).into_rgb8();
            sky_finder().ok()?.find(&img)
        });
        let found = found.ok().flatten();
        if OPENED.load(Ordering::Relaxed) == 0 {
            let_go();
        }
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            let g = ui.global::<E>();
            g.set_sky_seen(if found.is_some() { 2 } else { 3 });
            with(&ui, |e| {
                e.seeking = false;
                g.set_settling(e.seeking_front && e.edit.blur.is_some());
                if !e.photo.as_ref().is_some_and(|p| Arc::ptr_eq(p, &photo)) {
                    return;
                }
                // (a new sky reaches to where something was, now: that's the same step still)
                let settled = e.past[e.at] == e.edit;
                if let (Some(s), Some(at)) = (&mut e.edit.sky, &found)
                    && settled
                    && gone == e.edit.gone
                    && s.sky.at != *at
                {
                    s.sky = Arc::new(s.sky.moved(at.clone()));
                    e.past[e.at] = e.edit.clone();
                }
                e.sky = Some((gone, found));
            });
        });
    });
}

/// Who or what is in front? When it's about the blur, and again when something was taken out.
fn look_for_front(e: &mut Editing, ui: &PhotosWindow) {
    let g = ui.global::<E>();
    let about = g.get_tool() == 6 || e.edit.blur.is_some();
    let known = e.front.as_ref().is_some_and(|(g, _)| *g == e.edit.gone);
    if !about || known || e.seeking_front || !g.get_can_blur() || e.past[e.at] != e.edit {
        return;
    }
    let Some(photo) = e.photo.clone() else { return };
    e.seeking_front = true;
    // (a save now would still have what was taken out sharp)
    g.set_settling(e.edit.blur.is_some() || e.seeking && e.edit.sky.is_some());
    if e.front.is_none() {
        g.set_front_seen(1);
    }
    let gone = e.edit.gone.clone();
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let found = std::panic::catch_unwind(|| {
            let mut img = (*photo).clone();
            for p in &gone {
                p.put(&mut img, true);
            }
            let img = image::DynamicImage::ImageRgba8(img).into_rgb8();
            backdrop::find(&fetch::folder(), &img)
        });
        give_back();
        let found = found.unwrap_or_else(|_| Err(tr!("Something went wrong.")));
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            let g = ui.global::<E>();
            let why = found.as_ref().err().cloned();
            let found = found.ok().flatten().map(Arc::new);
            g.set_front_seen(if found.is_some() { 2 } else { 3 });
            with(&ui, |e| {
                e.seeking_front = false;
                g.set_settling(e.seeking && e.edit.sky.is_some());
                if !e.photo.as_ref().is_some_and(|p| Arc::ptr_eq(p, &photo)) {
                    return;
                }
                // (the same step still, with what's in front now; or nothing is)
                let settled = e.past[e.at] == e.edit && gone == e.edit.gone;
                if settled && e.edit.blur.as_ref().map(|b| &b.front) != found.as_ref() {
                    let much = e.edit.blur.as_ref().map(|b| b.much);
                    e.edit.blur = much
                        .zip(found.clone())
                        .map(|(much, front)| Blur { front, much });
                    e.past[e.at] = e.edit.clone();
                }
                e.front = Some((gone, found));
            });
            if let Some(why) = why {
                g.set_problem(why.into());
            }
        });
    });
}

/// The skies to choose from, each with a small picture. `take`: one that goes into the photo then.
fn show_skies(ui: &PhotosWindow, take: Option<PathBuf>) {
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let all: Vec<_> = sky::kept(&sky::folder())
            .into_iter()
            .take(30)
            .filter_map(|p| {
                let img = image::open(&p).ok()?;
                let t = img.resize_to_fill(180, 120, image::imageops::FilterType::Triangle);
                let t = t.into_rgba8();
                let t = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(t.as_raw(), 180, 120);
                Some((p, t))
            })
            .collect();
        let _ = w.upgrade_in_event_loop(move |ui| {
            let (files, tiles): (Vec<_>, Vec<_>) = all
                .into_iter()
                .map(|(p, t)| (p, Image::from_rgba8(t)))
                .unzip();
            let g = ui.global::<E>();
            g.set_skies(ModelRc::new(VecModel::from(tiles)));
            let i = take.and_then(|t| files.iter().position(|f| *f == t));
            with(&ui, |e| e.skies = files);
            if let Some(i) = i {
                let nth = PICKED.fetch_add(1, Ordering::Relaxed) + 1;
                take_sky(&ui, i, nth);
            }
        });
    });
}

/// Counts what was picked: of two in a row the last one counts, whichever is read first.
static PICKED: AtomicU64 = AtomicU64::new(0);

fn take_sky(ui: &PhotosWindow, i: usize, nth: u64) {
    let what = NOW.with(|n| {
        let n = n.borrow();
        let e = n.as_ref()?;
        let at = e.sky.clone()?.1?;
        Some((e.skies.get(i)?.clone(), at, e.icc.clone()))
    });
    let Some((file, at, icc)) = what else { return };
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let sky = image::open(&file)
            .ok()
            .map(|i| Sky::new(file, i.into_rgb8(), at, icc.as_deref()));
        let _ = w.upgrade_in_event_loop(move |ui| {
            if let Some(mut sky) = sky
                && OPENED.load(Ordering::Relaxed) == opened
                && PICKED.load(Ordering::Relaxed) == nth
            {
                change(&ui, true, |e| {
                    // (it may have been found anew in the meantime)
                    if let Some((_, Some(at))) = &e.sky
                        && *at != sky.at
                    {
                        sky = sky.moved(at.clone());
                    }
                    let now = e.edit.sky.as_ref();
                    e.edit.sky = Some(NewSky {
                        sky: Arc::new(sky),
                        turned: now.is_some_and(|s| s.turned),
                        light: now.map_or(0.5, |s| s.light),
                    });
                });
            }
        });
    });
}

/// Keeps the sky of a photo, wherever that is, and puts it in the one that's open. `done`: how that
/// went (why not); it says whether it's still wanted.
pub fn keep_sky(
    ui: &PhotosWindow,
    file: PathBuf,
    done: impl FnOnce(&PhotosWindow, Option<String>) -> bool + Send + 'static,
) {
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let made = std::panic::catch_unwind(|| {
            let file = crate::online::here(&file)?;
            sky::keep(&sky::folder(), &file, &*sky_finder()?)
        });
        let made = made.unwrap_or_else(|_| Err(tr!("This photo can't be read.")));
        if OPENED.load(Ordering::Relaxed) == 0 {
            let_go();
        }
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            let (new, why) = match made {
                Ok(p) => (Some(p), None),
                Err(e) => (None, Some(e)),
            };
            let wanted = done(&ui, why);
            if new.is_some() {
                show_skies(&ui, new.filter(|_| wanted));
            }
        });
    });
}

/// Asks for photos that aren't in Photos, keeps the sky of each, and puts in the last one.
pub fn add_skies(ui: &PhotosWindow) {
    let g = ui.global::<E>();
    if g.get_adding_sky() {
        return;
    }
    g.set_adding_sky(true);
    g.set_problem("".into());
    let opened = OPENED.load(Ordering::Relaxed);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let title = tr!("Photos with a sky you like");
        let picked = crate::desktop::pick_photos(&title, &tr!("Photos"), &tr!("All files"));
        let picked = picked.map_err(|_| tr!("The folder picker couldn't be opened."));
        let done = std::panic::catch_unwind(|| {
            let (mut why, mut last) = (None, None);
            for p in picked? {
                match sky::keep(&sky::folder(), &p, &*sky_finder()?) {
                    Ok(p) => last = Some(p),
                    Err(e) => why = Some(e),
                }
            }
            Ok((why, last))
        });
        let done = done.unwrap_or_else(|_| Err(tr!("This photo can't be read.")));
        if OPENED.load(Ordering::Relaxed) == 0 {
            let_go();
        }
        let _ = w.upgrade_in_event_loop(move |ui| {
            let g = ui.global::<E>();
            g.set_adding_sky(false);
            let (why, last) = done.unwrap_or_else(|e| (Some(e), None));
            let same = OPENED.load(Ordering::Relaxed) == opened;
            if let Some(why) = why.filter(|_| same) {
                g.set_problem(why.into());
            }
            show_skies(&ui, last.filter(|_| same));
        });
    });
}

/// Connects the screen. `save` gets the photo, what to do to it, and whether to make a copy.
pub fn setup(ui: &PhotosWindow, save: impl Fn(PathBuf, Edit, bool) + 'static) {
    let w = ui.as_weak();
    std::thread::spawn(move || draw_previews(w));
    let g = ui.global::<E>();
    // (each with the window, as long as there is one)
    macro_rules! on {
        ($name:ident, |$ui:ident $(, $a:ident)*| $do:expr) => {{
            let w = ui.as_weak();
            g.$name(move |$($a),*| {
                if let Some($ui) = w.upgrade() {
                    let $ui = &$ui;
                    $do
                }
            });
        }};
    }
    on!(on_set_light, |ui, i, v, done| change(ui, done, |e| {
        let l = &mut e.edit.light;
        let all = [
            &mut l.exposure,
            &mut l.contrast,
            &mut l.highlights,
            &mut l.shadows,
            &mut l.warmth,
            &mut l.tint,
            &mut l.saturation,
            &mut l.sharpness,
            &mut l.vignette,
        ];
        if let Some(to) = all.into_iter().nth(i as usize) {
            *to = v.clamp(-1.0, 1.0);
        }
    }));
    on!(on_copy_look, |ui| {
        let mut look = None;
        with(ui, |e| look = Look::of(&e.edit));
        if look.is_some() {
            *locked(&LOOK) = look;
            let g = ui.global::<E>();
            g.set_hint(
                tr!("Copied. Pick other photos, press Edit, and choose “The look you copied”.")
                    .into(),
            );
        }
    });
    on!(on_auto, |ui| {
        let mut fine = false;
        change(ui, true, |e| {
            // (a RAW's depends on the white that's chosen)
            if e.edit.raw.is_some() && !e.improved() {
                e.auto = None;
            }
            if let Some(p) = &e.photo {
                let to = *e.auto.get_or_insert_with(|| match (&e.edit.raw, &e.raw) {
                    (Some(how), Some((raw, _))) => raw.improved(how),
                    _ => edit::auto(p),
                });
                fine = to == Light::default();
                if !fine {
                    e.improve(to);
                }
            }
        });
        if fine {
            let g = ui.global::<E>();
            g.set_hint(tr!("There's nothing to improve in this one.").into());
        }
    });
    on!(on_set_filter, |ui, i| change(ui, true, |e| {
        e.edit.filter = Filter::ALL.get(i as usize).copied().unwrap_or_default();
        e.edit.filter_less = 0.0;
    }));
    on!(on_set_filter_amount, |ui, v, done| change(ui, done, |e| {
        e.edit.filter_less = 1.0 - v.clamp(0.0, 1.0);
    }));
    on!(on_set_straighten, |ui, v, done| change(ui, done, |e| {
        // (it settles on level when it's near)
        let v = (v * 10.0).round() / 10.0;
        e.edit.straighten = if v.abs() < 0.25 && !done { 0.0 } else { v };
    }));
    on!(on_turn, |ui, right| change(ui, true, |e| {
        e.edit.turn(right);
        e.tall = !e.tall;
    }));
    on!(on_mirror, |ui| change(ui, true, |e| e.edit.mirror()));
    on!(on_set_aspect, |ui, i| change(ui, true, |e| {
        if i != e.aspect {
            let (w, h) = e.edit.turned(e.size);
            e.tall = h > w;
        }
        e.aspect = i;
        if let Some(r) = e.ratio() {
            e.edit.crop = edit::crop_to(e.edit.crop, r);
        }
    }));
    on!(on_swap_aspect, |ui| change(ui, true, |e| {
        e.tall = !e.tall;
        if let Some(r) = e.ratio() {
            e.edit.crop = edit::crop_to(e.edit.crop, r);
        }
    }));
    on!(on_crop_start, |ui| with(ui, |e| e.grabbed = e.edit.crop));
    on!(on_crop_drag, |ui, sides, dx, dy| change(ui, false, |e| {
        e.edit.crop = edit::drag_crop(e.grabbed, sides as u8, dx, dy, e.ratio());
    }));
    on!(on_crop_end, |ui| change(ui, true, |_| {}));
    on!(on_crop_reset, |ui| change(ui, true, |e| {
        e.edit.crop = e.ratio().map_or(Crop::ALL, |r| edit::crop_to(Crop::ALL, r));
    }));
    on!(on_draw_start, |ui, x, y, pen, colour, thick| change(
        ui,
        false,
        |e| {
            let at = e.in_photo(x, y);
            let c = colour.to_argb_u8();
            let pen = [Pen::Pen, Pen::Marker, Pen::Arrow, Pen::Box][pen.clamp(0, 3) as usize];
            // (finer steps for thin lines)
            let width = 0.002 + 0.028 * thick * thick;
            e.edit.marks.push(Mark {
                pen,
                colour: [c.red, c.green, c.blue],
                width: if pen == Pen::Marker {
                    width * 3.0
                } else {
                    width
                },
                points: vec![at],
            });
        }
    ));
    on!(on_draw_to, |ui, x, y| change(ui, false, |e| {
        let at = e.in_photo(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        if let Some(m) = e.edit.marks.last_mut() {
            if matches!(m.pen, Pen::Arrow | Pen::Box) {
                m.points.truncate(1);
            }
            m.points.push(at);
        }
    }));
    on!(on_draw_end, |ui| change(ui, true, |e| {
        // (a click with the arrow or the box draws nothing)
        if e.edit
            .marks
            .last()
            .is_some_and(|m| matches!(m.pen, Pen::Arrow | Pen::Box) && m.points.len() < 2)
        {
            e.edit.marks.pop();
        }
    }));
    on!(on_marks_away, |ui| change(ui, true, |e| e
        .edit
        .marks
        .clear()));
    on!(on_pick_start, |ui, x, y, thick| change(ui, false, |e| {
        // (as thick on the screen, however little of the photo is left)
        let short = e.size.0.min(e.size.1) as f32;
        let width = thick * e.edit.size(e.size).0 as f32 / short;
        let at = e.in_photo(x, y);
        e.picked.push(Mark {
            pen: Pen::Marker,
            colour: [0x7e, 0xe0, 0xc3],
            width,
            points: vec![at],
        });
    }));
    on!(on_pick_to, |ui, x, y| change(ui, false, |e| {
        let at = e.in_photo(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        if let Some(m) = e.picked.last_mut() {
            m.points.push(at);
        }
    }));
    on!(on_pick_away, |ui| with(ui, |e| e.picked.clear()));
    on!(on_erase, |ui| {
        NOW.with(|n| {
            if let Some(e) = n.borrow_mut().as_mut() {
                erase(e, ui);
            }
        });
    });
    g.set_can_erase(fetch::has(&fetch::folder(), &eraser::FILES[0]));
    on!(on_get_eraser, |ui| {
        let there = |ui: &PhotosWindow| {
            let there = fetch::has(&fetch::folder(), &eraser::FILES[0]);
            ui.global::<E>().set_can_erase(there);
        };
        if ui.global::<E>().get_can_erase() {
            // (it's fetched again when it's needed)
            let _ = std::fs::remove_file(fetch::folder().join(eraser::FILES[0].name));
            there(ui);
            return;
        }
        GET_ERASER.turn(
            ui,
            |far| fetch::fetch(&fetch::folder(), &eraser::FILES, &tr!("the eraser"), far),
            |g, v| g.set_eraser_far(v),
            there,
        );
    });
    g.set_can_strong(has_strong());
    on!(on_get_strong, |ui| {
        let there = |ui: &PhotosWindow| {
            let g = ui.global::<E>();
            g.set_can_strong(has_strong());
            g.set_strong(g.get_can_strong());
        };
        if ui.global::<E>().get_can_strong() {
            for f in &strong::FILES {
                let _ = std::fs::remove_file(fetch::folder().join(f.name));
            }
            there(ui);
            return;
        }
        GET_STRONG.turn(
            ui,
            |far| {
                let who = tr!("the strong eraser");
                fetch::fetch(&fetch::folder(), &strong::FILES, &who, far)
            },
            |g, v| g.set_strong_far(v),
            there,
        );
    });
    on!(on_stop_erasing, |_ui| STOP.store(true, Ordering::Release));
    on!(on_get_ideas, |ui| GET_EYES.turn(
        ui,
        |far| framing::get(&fetch::folder(), &tr!("suggesting crops"), far),
        |g, v| g.set_ideas_far(v),
        |ui| {
            let there = framing::ready(&fetch::folder());
            ui.global::<E>().set_can_suggest(there);
            if there {
                with(ui, |e| e.framed = None);
            }
        }
    ));
    on!(on_level, |ui| {
        let lean = ui.global::<E>().get_lean();
        change(ui, true, |e| e.edit.straighten = lean);
    });
    on!(on_take_idea, |ui, i| change(ui, true, |e| {
        if let Some((shape, crop)) = e.ideas.get(i as usize) {
            e.edit.crop = *crop;
            (e.aspect, e.tall) = match shape {
                Shape::AsItIs => (1, e.tall),
                Shape::FourFive => (6, true),
                Shape::Square => (2, e.tall),
                Shape::Wide => (5, false),
            };
        }
    }));
    on!(on_undo, |ui| with(ui, |e| {
        if !e.picked.is_empty() {
            // (one stroke after the other, before what was done earlier)
            if !ui.global::<E>().get_erasing() {
                e.picked.pop();
            }
        } else if e.at > 0 {
            e.at -= 1;
            e.edit = e.past[e.at].clone();
        }
    }));
    on!(on_redo, |ui| with(ui, |e| {
        if e.at + 1 < e.past.len() {
            e.at += 1;
            e.edit = e.past[e.at].clone();
        }
    }));
    on!(on_without, |ui, i| {
        let g = ui.global::<E>();
        let mut held = None;
        change(ui, true, |e| {
            let to = e.edit.without(i as usize);
            if to.raw.is_some() != e.edit.raw.is_some() {
                if e.edit.replaces() || g.get_erasing() {
                    held = Some(raw_held());
                } else if in_the_way(e) {
                    held = Some(shape_held());
                }
            }
            if held.is_none() {
                e.edit = to;
            }
        });
        if let Some(why) = held {
            g.set_hint(why.into());
        }
    });
    on!(on_develop_raw, |ui| develop_raw(ui));
    on!(on_set_balance, |ui, i| {
        WHITES.fetch_add(1, Ordering::Relaxed);
        let g = ui.global::<E>();
        g.set_spotting(i == 7 && !g.get_spotting());
        let to = match i {
            0 => Balance::Camera,
            1 => return find_white(ui, None),
            2 => Balance::Daylight,
            3 => Balance::Cloudy,
            4 => Balance::Shade,
            5 => Balance::Lamp,
            6 => Balance::Tube,
            _ => return,
        };
        set_raw(ui, true, |d| d.balance = to);
    });
    on!(on_spot, |ui, x, y| {
        let mut at = None;
        with(ui, |e| at = Some(e.in_photo(x, y)));
        find_white(ui, at);
    });
    on!(on_set_noise, |ui, v, done| set_raw(ui, done, |d| d.noise =
        v.clamp(0.0, 1.0)));
    on!(on_set_colour_noise, |ui, v, done| set_raw(ui, done, |d| {
        d.colour_noise = v.clamp(0.0, 1.0)
    }));
    on!(on_turn_lens, |ui| {
        if ui.global::<E>().get_raw_held() || ui.global::<E>().get_erasing() {
            ui.global::<E>().set_hint(raw_held().into());
        } else {
            set_raw(ui, true, |d| d.lens = !d.lens);
        }
    });
    on!(on_turn_deep, |ui| set_raw(ui, true, |d| d.deep = !d.deep));
    on!(on_all_away, |ui| change(ui, true, |e| {
        e.edit = Edit::default();
        e.aspect = 0;
    }));
    on!(on_tool_changed, |ui| {
        with(ui, |_| {});
        if ui.global::<E>().get_tool() == 5 {
            show_skies(ui, None);
        }
    });
    on!(on_take_sky, |ui, i| {
        let nth = PICKED.fetch_add(1, Ordering::Relaxed) + 1;
        if i < 0 {
            change(ui, true, |e| e.edit.sky = None);
        } else {
            take_sky(ui, i as usize, nth);
        }
    });
    on!(on_forget_sky, |ui, i| {
        let file = NOW.with(|n| n.borrow().as_ref()?.skies.get(i as usize).cloned());
        // (only Photos' own copy of it: the photo it's from stays as it is)
        if let Some(Err(e)) = file.map(std::fs::remove_file) {
            let why = tr!("It couldn't be removed: {}", e);
            ui.global::<E>().set_problem(why.into());
        }
        show_skies(ui, None);
    });
    on!(on_turn_sky, |ui| change(ui, true, |e| {
        if let Some(s) = &mut e.edit.sky {
            s.turned = !s.turned;
        }
    }));
    on!(on_set_sky_light, |ui, v, done| change(ui, done, |e| {
        if let Some(s) = &mut e.edit.sky {
            s.light = v.clamp(0.0, 1.0);
        }
    }));
    on!(on_set_blur, |ui, v, done| change(ui, done, |e| {
        let front = e.front.as_ref().and_then(|(_, f)| f.clone());
        e.edit.blur = front.filter(|_| v >= 0.005).map(|front| Blur {
            front,
            much: v.min(1.0),
        });
    }));
    g.set_can_blur(fetch::has(&fetch::folder(), &backdrop::FILE));
    on!(on_get_blur, |ui| GET_BLUR.turn(
        ui,
        |far| {
            let who = tr!("the background blur");
            fetch::fetch(&fetch::folder(), &[backdrop::FILE], &who, far)
        },
        |g, v| g.set_blur_far(v),
        |ui| {
            let there = fetch::has(&fetch::folder(), &backdrop::FILE);
            ui.global::<E>().set_can_blur(there);
            with(ui, |_| {});
        }
    ));
    on!(on_compare, |ui, _on| with(ui, |_| {}));
    on!(on_leave, |ui| {
        if ui.global::<E>().get_saving() {
            return;
        }
        if unsaved(ui) {
            ui.global::<E>().set_leaving(true);
        } else {
            close(ui);
        }
    });
    on!(on_really_leave, |ui| close(ui));
    on!(on_save, |ui, copy| {
        let what = NOW.with(|n| {
            n.borrow()
                .as_ref()
                .filter(|e| e.photo.is_some() && !e.edit.is_nothing())
                .map(|e| (e.path.clone(), e.edit.clone()))
        });
        if let Some((path, edit)) = what {
            ui.global::<E>().set_saving(true);
            save(path, edit, copy);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_another_shape_is_in_the_way() {
        assert!(other_shape((6000, 3375), (6000, 4000)));
        assert!(!other_shape((6000, 4000), (6024, 4016)));
        assert!(!other_shape((1620, 1080), (6000, 4000)));
        assert!(!other_shape((0, 0), (0, 0)));
    }
}
