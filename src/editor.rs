// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The editor's screen: what's being done to the open photo, every step of it, and the preview,
//! drawn on a thread of its own from a copy that's as big as the window needs.

use drivedeck_core::tr;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use image::RgbaImage;
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::app::{E, FilterTile, PhotosWindow};
use crate::engine::edit::{self, Crop, Edit, Filter, Light, Mark, Pen};
use crate::engine::{save, thumbs};

/// The preview's longer side.
const SIDE: u32 = 1920;

/// What to draw next: only the latest matters.
struct Job {
    photo: Arc<RgbaImage>,
    edit: Edit,
    opened: u64,
}

static NEXT: (Mutex<Option<Job>>, Condvar) = (Mutex::new(None), Condvar::new());
static OPENED: AtomicU64 = AtomicU64::new(0);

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
}

thread_local!(static NOW: RefCell<Option<Editing>> = const { RefCell::new(None) });

fn with(ui: &PhotosWindow, f: impl FnOnce(&mut Editing)) {
    NOW.with(|n| {
        if let Some(e) = n.borrow_mut().as_mut() {
            f(e);
            show(e, ui);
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
            _ => return None,
        };
        Some(if self.tall { 1.0 / r } else { r } * h / w)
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
    }
    g.set_can_undo(e.at > 0);
    g.set_can_redo(e.at + 1 < e.past.len());
    g.set_has_marks(!e.edit.marks.is_empty());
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
        edit,
        opened: OPENED.load(Ordering::Relaxed),
    });
    NEXT.1.notify_one();
}

/// Draws previews for as long as the app runs. Light and colour are kept while only the drawing or
/// the shape changes: those then follow the hand without a wait.
fn draw_previews(ui: slint::Weak<PhotosWindow>) {
    let mut kept: Option<(Arc<RgbaImage>, Edit, RgbaImage)> = None;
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
                }
                next = NEXT.1.wait(next).unwrap_or_else(|e| e.into_inner());
            }
        };
        let colours = Edit {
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
            let mut img = (*job.photo).clone();
            colours.colours(&mut img);
            kept = Some((job.photo.clone(), colours, img));
        }
        let Some((_, _, coloured)) = &kept else {
            continue;
        };
        let out = job.edit.finish(coloured.clone());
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
    g.set_can_replace(save::same_kind(&path));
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
        };
        show(&e, ui);
        *n.borrow_mut() = Some(e);
    });
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let read = thumbs::decode(&path).map(|img| {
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
            (Arc::new(small.into_rgba8()), size, tiles)
        });
        let _ = w.upgrade_in_event_loop(move |ui| {
            if OPENED.load(Ordering::Relaxed) != opened {
                return;
            }
            let g = ui.global::<E>();
            g.set_ready(true);
            let Some((photo, size, tiles)) = read else {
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
                e.photo = Some(photo);
                e.size = size;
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
    let g = ui.global::<E>();
    g.set_leaving(false);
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
    on!(on_auto, |ui| change(ui, true, |e| {
        if let Some(p) = &e.photo {
            let keep = e.edit.light;
            e.edit.light = Light {
                warmth: keep.warmth,
                tint: keep.tint,
                sharpness: keep.sharpness,
                vignette: keep.vignette,
                ..edit::auto(p)
            };
        }
    }));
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
    on!(on_undo, |ui| with(ui, |e| {
        if e.at > 0 {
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
    on!(on_without, |ui, i| change(ui, true, |e| {
        e.edit = e.edit.without(i as usize);
    }));
    on!(on_all_away, |ui| change(ui, true, |e| {
        e.edit = Edit::default();
        e.aspect = 0;
    }));
    on!(on_tool_changed, |ui| with(ui, |_| {}));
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
