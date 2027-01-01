// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Plays the opened video in the viewer, in the photo's own place: so it zooms and moves the same
//! way. The graphics card draws it straight into the window's picture; where the window isn't
//! drawn with OpenGL, it's drawn in memory.

use drivedeck_core::tr;
use std::cell::RefCell;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use glow::HasContext;
use slint::{ComponentHandle, GraphicsAPI, Image, RenderingState, Rgba8Pixel, SharedPixelBuffer};

use crate::app::{PhotosWindow, V};
use crate::engine::hevc::{self, Why};
use crate::engine::motion::Short;
use crate::engine::mpv::{self, Event, Mpv, Picture};
use crate::shine::{self, Shared};

struct Playing {
    mpv: Arc<Mpv>,
    file: PathBuf,
    /// A video that's only in memory: there as long as this is.
    _held: Option<Short>,
    stop: Arc<AtomicBool>,
    /// It's drawn on a layer under the window instead (see `shine`).
    shine: Option<Arc<Shared>>,
    /// Draws it; made when the window's OpenGL is there.
    picture: Option<Picture>,
    size: Option<(u32, u32)>,
    /// How far it's turned to be shown so.
    turn: u32,
    /// How often Windows failed to make a picture of it (`no_hevc`).
    failed: u32,
    /// Where it was last asked to go, while the line is dragged.
    asked: Instant,
}

/// Two pictures on the graphics card: one's shown while the other is drawn.
struct Card {
    gl: glow::Context,
    drawn: Vec<(glow::Texture, glow::Framebuffer)>,
    size: (u32, u32),
    next: usize,
}

#[derive(Default)]
struct Player {
    now: Option<Playing>,
    card: Option<Card>,
    /// Drawers of videos that were left, which can only be ended while OpenGL is there.
    left: Vec<(Picture, Arc<Mpv>)>,
    /// The window is drawn with OpenGL.
    gl: bool,
}

thread_local!(static PLAYER: RefCell<Player> = RefCell::new(Player::default()));
static NUMBER: AtomicU64 = AtomicU64::new(0);

fn with(f: impl FnOnce(&mut Playing)) {
    PLAYER.with(|p| {
        if let Some(n) = p.borrow_mut().now.as_mut() {
            f(n);
        }
    });
}

pub fn setup(ui: &PhotosWindow) {
    let w = ui.as_weak();
    let ok = ui.window().set_rendering_notifier(move |state, api| {
        let GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
            return;
        };
        match state {
            RenderingState::RenderingSetup => PLAYER.with(|p| p.borrow_mut().gl = true),
            RenderingState::BeforeRendering => {
                if let Some(ui) = w.upgrade() {
                    draw(&ui, get_proc_address);
                    let hole = ui.get_hole().then(|| crate::bright::Place {
                        photo: [
                            ui.get_photo_x(),
                            ui.get_photo_y(),
                            ui.get_photo_w(),
                            ui.get_photo_h(),
                        ],
                        seen: [
                            ui.get_seen_x(),
                            ui.get_seen_y(),
                            ui.get_seen_w(),
                            ui.get_seen_h(),
                        ],
                    });
                    let shines = PLAYER.with(|p| {
                        let p = p.borrow();
                        p.now.as_ref().is_some_and(|n| n.shine.is_some())
                    });
                    let (video, photo) = if shines { (hole, None) } else { (None, hole) };
                    if shine::place(video, ui.window().scale_factor()) {
                        let _ = w.upgrade_in_event_loop(|ui| ui.window().request_redraw());
                    }
                    crate::bright::place(photo, ui.get_light() && !shines);
                }
            }
            RenderingState::RenderingTeardown => PLAYER.with(|p| {
                let mut p = p.borrow_mut();
                p.gl = false;
                end_left(&mut p);
                if let Some(n) = p.now.as_mut() {
                    n.picture = None;
                }
                p.card = None;
                drop(p);
                shine::end();
                crate::bright::end();
            }),
            _ => {}
        }
    });
    PLAYER.with(|p| p.borrow_mut().gl = ok.is_ok());

    let g = ui.global::<V>();
    let st = crate::settings::load();
    g.set_volume(st.volume.unwrap_or(1.0));
    g.set_muted(st.muted);
    let on = |f: fn(&PhotosWindow)| {
        let w = ui.as_weak();
        move || {
            if let Some(ui) = w.upgrade() {
                f(&ui);
            }
        }
    };
    g.on_toggle(on(|ui| {
        let g = ui.global::<V>();
        let (ended, playing) = (g.get_ended(), g.get_playing());
        with(|n| {
            if ended {
                n.mpv.command(&["seek", "0", "absolute"]);
            }
            n.mpv.set_flag(c"pause", playing && !ended);
        });
    }));
    g.on_seek(|to, done| {
        with(|n| {
            // (while dragged: the nearest whole picture, which is quick)
            if done || n.asked.elapsed() > Duration::from_millis(60) {
                n.asked = Instant::now();
                let how = if done {
                    "absolute+exact"
                } else {
                    "absolute+keyframes"
                };
                n.mpv.command(&["seek", &format!("{to:.3}"), how]);
            }
        });
    });
    g.on_skip(|by| {
        with(|n| {
            n.mpv
                .command(&["seek", &format!("{by:.3}"), "relative+exact"]);
        });
    });
    g.on_frame(|back| {
        with(|n| {
            n.mpv.command(&[if back {
                "frame-back-step"
            } else {
                "frame-step"
            }]);
        });
    });
    g.on_mute(on(|ui| {
        let g = ui.global::<V>();
        g.set_muted(!g.get_muted());
        if !g.get_muted() && g.get_volume() < 0.01 {
            g.set_volume(0.5);
        }
        sound(ui, true);
    }));
    let w = ui.as_weak();
    g.on_set_volume(move |v, done| {
        if let Some(ui) = w.upgrade() {
            let g = ui.global::<V>();
            g.set_volume(v);
            g.set_muted(false);
            sound(&ui, done);
        }
    });
}

/// How loud, told to the player; and kept for the next time.
fn sound(ui: &PhotosWindow, keep: bool) {
    let g = ui.global::<V>();
    let (v, muted) = (g.get_volume(), g.get_muted());
    with(|n| {
        n.mpv.set_number(c"volume", f64::from(v) * 100.0);
        n.mpv.set_flag(c"mute", muted);
    });
    if keep {
        let mut st = crate::settings::load();
        st.volume = Some(v);
        st.muted = muted;
        crate::settings::save(&st);
    }
}

/// Starts the opened video.
pub fn open(ui: &PhotosWindow, file: PathBuf) {
    start(ui, file, None, false);
}

/// Plays the few seconds of a photo that moves, once, over the photo: from a file beside it, or
/// from one in memory. `unasked`: it began by itself, so without its sound, and nothing is said
/// when it can't be played.
pub fn open_motion(ui: &PhotosWindow, file: PathBuf, held: Option<Short>, unasked: bool) {
    UNASKED.store(unasked, Ordering::Relaxed);
    start(ui, file, held, true);
}

static UNASKED: AtomicBool = AtomicBool::new(false);

/// A new picture of what plays.
fn show(ui: &PhotosWindow, i: Image) {
    if ui.global::<V>().get_motion() {
        ui.set_moving(i);
        ui.global::<V>().set_moving(true);
    } else {
        ui.set_photo(i);
    }
}

fn start(ui: &PhotosWindow, file: PathBuf, held: Option<Short>, motion: bool) {
    close(ui);
    let g = ui.global::<V>();
    g.set_active(!motion);
    g.set_motion(motion);
    g.set_ended(false);
    g.set_at(0.0);
    g.set_length(0.0);
    let volume = format!("{:.0}", g.get_volume() * 100.0);
    let unasked = motion && UNASKED.load(Ordering::Relaxed);
    let Some(mpv) = Mpv::new(&[
        ("hwdec", "auto-safe"),
        ("audio-client-name", "DriveDeck Photos"),
        ("volume", &volume),
        (
            "mute",
            if g.get_muted() || unasked {
                "yes"
            } else {
                "no"
            },
        ),
        ("hr-seek", "yes"),
        // Colour is enlarged the simple way. The finer way (mpv's own choice) drew black and coloured
        // lines through every picture the card had decoded, on an NVIDIA card (2026-12-22; six
        // formats checked picture by picture, with it and without).
        ("cscale", "bilinear"),
        // (its size is rounded to whole dots: a hair of black at the bottom otherwise)
        ("keepaspect", "no"),
    ]) else {
        if unasked {
            g.set_motion(false);
            return;
        }
        g.set_problem(mpv::missing().into());
        g.set_motion(false);
        ui.set_v_need(3);
        // (a slideshow doesn't wait for it)
        crate::app::moved_through();
        return;
    };
    g.set_playing(true);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed) + 1;
    let stop = Arc::new(AtomicBool::new(false));
    let gl = PLAYER.with(|p| p.borrow().gl);
    let shine = (gl && !motion && shine::can(ui))
        .then(|| start_shine(ui, mpv.clone(), file.clone(), number))
        .flatten();
    listen(ui, &mpv, &stop, number, shine.clone());
    PLAYER.with(|p| {
        let mut p = p.borrow_mut();
        p.now = Some(Playing {
            mpv: mpv.clone(),
            file: file.clone(),
            _held: held,
            stop: stop.clone(),
            shine,
            picture: None,
            size: None,
            turn: 0,
            failed: 0,
            asked: Instant::now(),
        });
    });
    if gl {
        // (it starts once there's something to draw into)
        ui.window().request_redraw();
    } else {
        in_memory(ui, mpv, file, stop, number);
    }
    crate::desktop::awake(true);
}

/// Under the window, on a screen with room above white; or not after all.
fn start_shine(
    ui: &PhotosWindow,
    mpv: Arc<Mpv>,
    file: PathBuf,
    number: u64,
) -> Option<Arc<Shared>> {
    let (w, back) = (ui.as_weak(), ui.as_weak());
    let ready = move |hdr| {
        let _ = w.upgrade_in_event_loop(move |ui| {
            if NUMBER.load(Ordering::Relaxed) == number && ui.global::<V>().get_active() {
                ui.set_bright(hdr);
                ui.set_light(true);
                ui.window().request_redraw();
            }
        });
    };
    let no = move || {
        let _ = back.upgrade_in_event_loop(move |ui| {
            if NUMBER.load(Ordering::Relaxed) == number {
                with(|n| n.shine = None);
                ui.window().request_redraw();
            }
        });
    };
    shine::start(ui, mpv, file, ready, no)
}

/// Waits, or goes on.
pub fn pause(on: bool) {
    with(|n| n.mpv.set_flag(c"pause", on));
}

/// Stops it, and forgets it.
pub fn close(ui: &PhotosWindow) {
    let g = ui.global::<V>();
    g.set_active(false);
    g.set_motion(false);
    g.set_moving(false);
    g.set_playing(false);
    g.set_problem("".into());
    let was = PLAYER.with(|p| {
        let mut p = p.borrow_mut();
        let mut n = p.now.take()?;
        n.stop.store(true, Ordering::Release);
        n.mpv.command(&["stop"]);
        n.mpv.wake();
        if let Some(s) = &n.shine {
            s.stop();
        }
        if let Some(pic) = n.picture.take() {
            p.left.push((pic, n.mpv.clone()));
        }
        Some(n)
    });
    if was.is_some() {
        crate::desktop::awake(false);
        ui.window().request_redraw();
        // (its end can take a moment, with the sound: not on the window's thread)
        std::thread::spawn(move || drop(was));
    }
}

/// Ends the drawers of videos that were left.
fn end_left(p: &mut Player) {
    for (picture, mpv) in p.left.drain(..) {
        drop(picture);
        std::thread::spawn(move || drop(mpv));
    }
}

fn listen(
    ui: &PhotosWindow,
    mpv: &Arc<Mpv>,
    stop: &Arc<AtomicBool>,
    number: u64,
    shine: Option<Arc<Shared>>,
) {
    let (mpv, stop, w) = (mpv.clone(), stop.clone(), ui.as_weak());
    std::thread::spawn(move || {
        let said = Mutex::new(Instant::now() - Duration::from_secs(1));
        mpv.listen(stop, |e| {
            match (&shine, &e) {
                (Some(s), Event::Size(w, h, _)) => s.size(*w, *h),
                (Some(s), Event::Hdr(on)) => s.hdr(*on),
                _ => {}
            }
            // (where it is changes with every picture: ten times a second is enough to show)
            if matches!(e, Event::At(_)) {
                let mut t = said.lock().unwrap_or_else(|e| e.into_inner());
                if t.elapsed() < Duration::from_millis(100) {
                    return;
                }
                *t = Instant::now();
            }
            let _ = w.upgrade_in_event_loop(move |ui| {
                if NUMBER.load(Ordering::Relaxed) != number {
                    return;
                }
                let g = ui.global::<V>();
                // (a photo that moved: once through, and it's the photo again)
                if g.get_motion() {
                    match e {
                        Event::Ended(true) => {
                            close(&ui);
                            crate::app::moved_through();
                        }
                        Event::Failed => {
                            close(&ui);
                            crate::app::moved_through();
                            if UNASKED.load(Ordering::Relaxed) {
                                return;
                            }
                            ui.set_note(
                                tr!("The moving part of this photo can't be played").into(),
                            );
                            ui.set_note_undo(false);
                        }
                        Event::Hevc(why) if why != Why::Failed => {
                            close(&ui);
                            crate::app::moved_through();
                            if UNASKED.load(Ordering::Relaxed) {
                                return;
                            }
                            match hevc::words(why, true) {
                                Some(t) => ui.set_note(t.into()),
                                None => return ui.invoke_ask_need(HEVC),
                            }
                            ui.set_note_undo(false);
                        }
                        Event::Size(w, h, turn) => {
                            with(|n| (n.size, n.turn) = (Some((w, h)), turn))
                        }
                        _ => {}
                    }
                    return;
                }
                match e {
                    Event::Peak(t) => with(|n| {
                        if let Some(s) = &n.shine {
                            shine::peak(&ui, s, t);
                        }
                    }),
                    Event::At(t) => g.set_at(t as f32),
                    Event::Length(t) => g.set_length(t as f32),
                    Event::Paused(p) => {
                        g.set_playing(!p && !g.get_ended());
                        crate::desktop::awake(!p);
                    }
                    Event::Ended(e) => {
                        g.set_ended(e);
                        if e && nothing_seen() {
                            no_hevc(&ui, Why::Failed, true);
                        }
                        if e {
                            g.set_playing(false);
                            g.set_at(g.get_length());
                            crate::desktop::awake(false);
                        } else {
                            with(|n| n.mpv.set_flag(c"pause", false));
                            g.set_playing(true);
                        }
                    }
                    Event::Size(w, h, turn) => {
                        with(|n| (n.size, n.turn) = (Some((w, h)), turn));
                        ui.set_v_full_width(w as f32);
                        ui.set_v_full_height(h as f32);
                    }
                    Event::Hdr(_) => {}
                    Event::Failed => {
                        // (what Windows said of it comes first)
                        if nothing_seen() {
                            no_hevc(&ui, Why::Failed, true);
                        }
                        if g.get_problem().is_empty() {
                            g.set_problem(damaged().into());
                        }
                        g.set_playing(false);
                        crate::desktop::awake(false);
                    }
                    Event::Hevc(why) => no_hevc(&ui, why, false),
                }
            });
        });
    });
}

fn damaged() -> String {
    tr!("This video can't be played. It may be damaged.")
}

/// It's over, and Windows never made a picture of it.
fn nothing_seen() -> bool {
    let mut nothing = false;
    with(|n| nothing = n.failed > 0 && n.size.is_none());
    nothing
}

/// As `app::need_kind` counts.
const HEVC: i32 = 4;

/// Windows gave no picture of a video in HEVC: it's said why, instead of playing only its sound. `Failed` may be one picture that's damaged,
/// of many: that only counts when there never was one, and after a while of it, or when it's `over`.
fn no_hevc(ui: &PhotosWindow, why: Why, over: bool) {
    let mut enough = over;
    with(|n| {
        n.failed += 1;
        enough |= why != Why::Failed || (n.size.is_none() && n.failed >= 30);
    });
    let g = ui.global::<V>();
    // (mpv may have said that it's over before it says why: a reason takes the place of "it may be damaged", and never of another reason)
    let told = g.get_problem() == damaged().as_str();
    if !enough || !(g.get_problem().is_empty() || told) {
        return;
    }
    with(|n| n.mpv.command(&["stop"]));
    let text = hevc::words(why, true).unwrap_or_else(|| {
        tr!("This video can't be played yet: Windows is missing the part for HEVC, and it can be added.")
    });
    g.set_problem(text.into());
    g.set_playing(false);
    crate::desktop::awake(false);
    if why == Why::Missing {
        ui.set_v_need(HEVC);
    }
    // (a slideshow doesn't wait for it)
    crate::app::moved_through();
}

/// How big to draw it: as big as it's seen, never bigger than it is.
fn drawn_size(ui: &PhotosWindow, size: (u32, u32), most: u32) -> (u32, u32) {
    let seen = ui.get_fit_w().max(ui.get_fit_h()) * ui.get_zoom() * ui.window().scale_factor();
    let long = size.0.max(size.1) as f32;
    let k = (seen.max(64.0).min(most as f32) / long).min(1.0);
    let side = |v: u32| ((v as f32 * k).round() as u32).max(2);
    (side(size.0), side(size.1))
}

/// With the window's OpenGL there, just before it draws itself.
fn draw(ui: &PhotosWindow, address: &dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void) {
    let image = PLAYER.with(|p| {
        let mut p = p.borrow_mut();
        if p.now.is_none() && p.left.is_empty() {
            return None;
        }
        // SAFETY: the window's context is current here.
        let card = p.card.get_or_insert_with(|| unsafe {
            Card {
                gl: glow::Context::from_loader_function_cstr(|n| address(n)),
                drawn: Vec::new(),
                size: (0, 0),
                next: 0,
            }
        });
        // SAFETY: as above. What mpv changes that the window's own drawing counts on is put back.
        let state = unsafe { State::of(&card.gl) };
        end_left(&mut p);
        let out = draw_now(&mut p, ui, address);
        if let Some(card) = &p.card {
            // SAFETY: as above.
            unsafe { state.back(&card.gl) };
        }
        out
    });
    if let Some(i) = image {
        show(ui, i);
    }
}

fn draw_now(
    p: &mut Player,
    ui: &PhotosWindow,
    address: &dyn Fn(&std::ffi::CStr) -> *const std::ffi::c_void,
) -> Option<Image> {
    let (n, card) = (p.now.as_mut()?, p.card.as_mut()?);
    if n.shine.is_some() {
        return None;
    }
    if n.picture.is_none() {
        let w = ui.as_weak();
        let waiting = Arc::new(AtomicBool::new(false));
        n.picture = Picture::with_gl(
            &n.mpv,
            address,
            Box::new(move || {
                if !waiting.swap(true, Ordering::AcqRel) {
                    let waiting = waiting.clone();
                    let _ = w.upgrade_in_event_loop(move |ui| {
                        waiting.store(false, Ordering::Release);
                        ui.window().request_redraw();
                    });
                }
            }),
        );
        if n.picture.is_none() {
            ui.global::<V>()
                .set_problem(tr!("This video can't be shown on this screen.").into());
            return None;
        }
        n.mpv.play(&n.file);
    }
    let picture = n.picture.as_ref()?;
    let new = picture.is_new();
    let size = drawn_size(ui, n.size?, 8192);
    if !new && size == card.size {
        return None;
    }
    // SAFETY: the context is current; everything made here is used with it only.
    unsafe {
        if card.size != size || card.drawn.is_empty() {
            for (t, f) in card.drawn.drain(..) {
                card.gl.delete_framebuffer(f);
                card.gl.delete_texture(t);
            }
            for _ in 0..2 {
                card.drawn.push(target(&card.gl, size)?);
            }
            card.size = size;
        }
        card.next = (card.next + 1) % card.drawn.len();
        let (texture, fbo) = card.drawn[card.next];
        picture.draw_into(fbo.0.get() as i32, size.0, size.1, glow::RGBA8);
        let id: NonZeroU32 = texture.0;
        Some(slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(id, size.into()).build())
    }
}

/// A picture on the card and what's needed to draw into it.
unsafe fn target(
    gl: &glow::Context,
    (w, h): (u32, u32),
) -> Option<(glow::Texture, glow::Framebuffer)> {
    // SAFETY: plain OpenGL with the context the caller says is current.
    unsafe {
        let t = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        for (k, v) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
        }
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA as i32,
            w as i32,
            h as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );
        let f = gl.create_framebuffer().ok()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(t),
            0,
        );
        Some((t, f))
    }
}

/// What mpv and this file change in OpenGL, as it was.
struct State {
    fbo: i32,
    view: [i32; 4],
    unit: i32,
    texture: i32,
    buffer: i32,
    program: i32,
    align: i32,
    blend: bool,
}

impl State {
    unsafe fn of(gl: &glow::Context) -> State {
        // SAFETY: only asks, with the context the caller says is current.
        unsafe {
            let mut view = [0; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            let get = |k| gl.get_parameter_i32(k);
            State {
                fbo: get(glow::FRAMEBUFFER_BINDING),
                view,
                unit: get(glow::ACTIVE_TEXTURE),
                texture: get(glow::TEXTURE_BINDING_2D),
                buffer: get(glow::ARRAY_BUFFER_BINDING),
                program: get(glow::CURRENT_PROGRAM),
                align: get(glow::UNPACK_ALIGNMENT),
                blend: gl.is_enabled(glow::BLEND),
            }
        }
    }

    unsafe fn back(&self, gl: &glow::Context) {
        let some = |v: i32| u32::try_from(v).ok().and_then(NonZeroU32::new);
        // SAFETY: puts back what `of` was told, with the same context.
        unsafe {
            gl.bind_framebuffer(
                glow::FRAMEBUFFER,
                some(self.fbo).map(glow::NativeFramebuffer),
            );
            let [x, y, w, h] = self.view;
            gl.viewport(x, y, w, h);
            gl.active_texture(self.unit as u32);
            gl.bind_texture(
                glow::TEXTURE_2D,
                some(self.texture).map(glow::NativeTexture),
            );
            gl.bind_buffer(
                glow::ARRAY_BUFFER,
                some(self.buffer).map(glow::NativeBuffer),
            );
            gl.use_program(some(self.program).map(glow::NativeProgram));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, self.align);
            if self.blend {
                gl.enable(glow::BLEND);
            } else {
                gl.disable(glow::BLEND);
            }
        }
    }
}

/// Without OpenGL: drawn in memory on a thread of its own.
fn in_memory(ui: &PhotosWindow, mpv: Arc<Mpv>, file: PathBuf, stop: Arc<AtomicBool>, number: u64) {
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let news = Arc::new((Mutex::new(false), Condvar::new()));
        let tell = news.clone();
        let Some(picture) = Picture::in_memory(
            &mpv,
            Box::new(move || {
                *tell.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
                tell.1.notify_one();
            }),
        ) else {
            return;
        };
        mpv.play(&file);
        // (its size, and how it's turned: the listener has them)
        let size: Arc<Mutex<Option<(u32, u32, u32)>>> = Arc::default();
        while !stop.load(Ordering::Acquire) {
            {
                let new = news.0.lock().unwrap_or_else(|e| e.into_inner());
                let mut new = news
                    .1
                    .wait_timeout_while(new, Duration::from_millis(300), |n| !*n)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                *new = false;
            }
            if !picture.is_new() {
                continue;
            }
            let ask = size.clone();
            let _ = w.upgrade_in_event_loop(move |ui| {
                with(|n| {
                    if let Some(s) = n.size {
                        let (w, h) = drawn_size(&ui, s, 1280);
                        *ask.lock().unwrap_or_else(|e| e.into_inner()) = Some((w, h, n.turn));
                    }
                });
            });
            let Some((dw, dh, turn)) = *size.lock().unwrap_or_else(|e| e.into_inner()) else {
                continue;
            };
            let Some(img) = picture.draw(dw, dh, turn) else {
                continue;
            };
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                img.as_raw(),
                img.width(),
                img.height(),
            );
            let _ = w.upgrade_in_event_loop(move |ui| {
                if NUMBER.load(Ordering::Relaxed) == number
                    && PLAYER.with(|p| p.borrow().now.is_some())
                {
                    show(&ui, Image::from_rgba8(buf));
                }
            });
        }
    });
}
