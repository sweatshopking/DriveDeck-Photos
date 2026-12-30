// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HDR videos that shine: as with photos (see `bright`), on a layer of their own right under the
//! window, which leaves a hole there. mpv draws each picture on the graphics card, 10 bits a colour, on
//! a thread and in an OpenGL of its own; the window isn't drawn again for it. The light goes to the
//! desktop as it is in the video, with a word on how bright it gets: the desktop knows the screen, and
//! leaves what isn't too bright for it alone (mpv would dim everything a little to make room).
//! Anywhere else, and for ordinary videos, `player` draws them into the window.

use std::cell::RefCell;
use std::ffi::CStr;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use glow::HasContext;
use glutin::config::{ColorBufferType, ConfigTemplateBuilder, GlConfig};
use glutin::context::{
    ContextApi, ContextAttributesBuilder, NotCurrentGlContext, PossiblyCurrentContext,
    PossiblyCurrentGlContext, Version,
};
use glutin::display::{Display, DisplayApiPreference, GlDisplay};
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use wayland_client::{Connection, Proxy};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_manager_v1::RenderIntent, wp_image_description_v1::WpImageDescriptionV1,
};

use crate::app::PhotosWindow;
use crate::bright::{self, Layer, Place};
use crate::engine::hdr::WHITE;
use crate::engine::mpv::{Mpv, Picture};

/// The biggest it's drawn, on either side.
const MOST: u32 = 8192;
/// How bright a video gets that doesn't say, or says something no camera or studio does: in nits.
const USUAL: u32 = 1000;

/// How much brighter than white the screen has to go for it. (Below that, mpv's own way of making an
/// ordinary video of it looks better.)
const WORTH: f32 = 1.25;

/// What the window and the player ask of the thread that draws.
#[derive(Default)]
struct Asked {
    /// Where to be seen, and how many dots the screen has for each of the window's. None: nowhere.
    at: Option<(Place, f32)>,
    size: Option<(u32, u32)>,
    hdr: Option<bool>,
    /// What its light means, and up to how bright.
    light: Option<(u32, WpImageDescriptionV1)>,
    /// mpv may have a new picture.
    news: bool,
    stop: bool,
    /// Something was asked, this many times; and as many were seen to.
    asked: u64,
    done: u64,
}

#[derive(Default)]
pub struct Shared {
    asked: Mutex<Asked>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ask(&self, f: impl FnOnce(&mut Asked)) -> u64 {
        let mut a = self.lock();
        f(&mut a);
        a.asked += 1;
        self.changed.notify_all();
        a.asked
    }

    /// As it's shown.
    pub fn size(&self, w: u32, h: u32) {
        self.ask(|a| a.size = Some((w, h)));
    }

    pub fn hdr(&self, on: bool) {
        self.ask(|a| a.hdr = Some(on));
    }

    pub fn stop(&self) {
        self.ask(|a| a.stop = true);
    }

    /// Waits until that's on its way to the desktop, but not long: the window has to go on.
    fn wait(&self, n: u64) {
        let a = self.lock();
        let most = Duration::from_millis(40);
        let _ = self.changed.wait_timeout_while(a, most, |a| a.done < n);
    }
}

/// One video's layer, as the window's thread knows it.
struct Shine {
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
    layer: wayland_client::protocol::wl_subsurface::WlSubsurface,
    at: Option<(Place, f32)>,
    /// Its changes wait for the window's next frame, so that the two move together.
    together: bool,
}

thread_local!(static ALL: RefCell<Vec<Shine>> = const { RefCell::new(Vec::new()) });

/// Whether a video may go this way: only on a screen with room above white.
pub fn can(ui: &PhotosWindow) -> bool {
    bright::room(ui).is_some()
}

/// Plays it on a layer of its own. None: that can't be here. `ready`: it has a first picture, and
/// whether that's HDR; the window can leave the hole. `no`: it has to go the usual way after all, and
/// nothing has been played yet. Both are called on that thread.
pub fn start(
    ui: &PhotosWindow,
    mpv: Arc<Mpv>,
    file: PathBuf,
    ready: impl Fn(bool) + Send + 'static,
    no: impl FnOnce() + Send + 'static,
) -> Option<Arc<Shared>> {
    bright::room(ui).filter(|r| *r >= WORTH)?;
    let light = bright::meaning(ui, USUAL)?;
    let (layer, connection) = bright::layer(ui)?;
    let shared = Arc::new(Shared::default());
    shared.lock().light = Some((USUAL, light));
    let (sub, on) = (layer.layer.clone(), shared.clone());
    let thread = std::thread::Builder::new().name("shine".into());
    let thread = thread
        .spawn(move || {
            let played = play(&layer, &connection, mpv, &file, &on, ready);
            layer.destroy();
            if let Some((_, l)) = on.lock().light.take() {
                l.destroy();
            }
            let _ = connection.flush();
            // (whoever waits needn't any more)
            on.lock().done = u64::MAX;
            on.changed.notify_all();
            if !played {
                no();
            }
        })
        .ok()?;
    ALL.with(|a| {
        let mut a = a.borrow_mut();
        a.retain(|s| !s.thread.is_finished());
        a.push(Shine {
            shared: shared.clone(),
            thread,
            layer: sub,
            at: None,
            together: true,
        });
    });
    Some(shared)
}

/// How bright it gets, as many times white as the file says.
pub fn peak(ui: &PhotosWindow, shared: &Shared, times: f64) {
    let top = nits(times);
    if shared.lock().light.as_ref().is_none_or(|(t, _)| *t == top) {
        return;
    }
    if let Some(l) = bright::meaning(ui, top) {
        shared.ask(|a| {
            if let Some((_, old)) = a.light.replace((top, l)) {
                old.destroy();
            }
        });
    }
}

/// (in steps, as for photos)
fn nits(times: f64) -> u32 {
    let n = times * f64::from(WHITE);
    if n > 250.0 && n <= 4100.0 {
        ((n / 100.0).round() * 100.0) as u32
    } else {
        USUAL
    }
}

/// Just before the window draws itself: where the hole is in that frame. True: another frame is
/// needed after this one.
pub fn place(at: Option<Place>, scale: f32) -> bool {
    ALL.with(|all| {
        let mut all = all.borrow_mut();
        let mut again = false;
        let last = all.len().saturating_sub(1);
        for (i, s) in all.iter_mut().enumerate() {
            let on = i == last && !s.shared.lock().stop;
            again |= s.place(at.filter(|_| on).map(|p| (p, scale)));
        }
        all.retain(|s| !s.thread.is_finished());
        again
    })
}

/// The window goes: every layer before it does.
pub fn end() {
    for s in ALL.with(|a| std::mem::take(&mut *a.borrow_mut())) {
        s.shared.ask(|a| (a.stop, a.at) = (true, None));
        let _ = s.thread.join();
    }
}

impl Shine {
    fn place(&mut self, at: Option<(Place, f32)>) -> bool {
        if self.thread.is_finished() {
            return false;
        }
        if self.at == at {
            // (from here on its pictures don't wait for the window)
            if at.is_some() && std::mem::take(&mut self.together) {
                self.layer.set_desync();
            }
            return false;
        }
        self.at = at;
        self.together = true;
        self.layer.set_sync();
        if let Some((p, _)) = &at {
            let [x, y, ..] = p.seen.map(|v| v.round() as i32);
            self.layer.set_position(x, y);
        }
        let n = self.shared.ask(|a| a.at = at);
        self.shared.wait(n);
        at.is_some()
    }
}

/// False: nothing was played.
fn play(
    layer: &Layer,
    connection: &Connection,
    mpv: Arc<Mpv>,
    file: &Path,
    shared: &Arc<Shared>,
    ready: impl Fn(bool),
) -> bool {
    // (an ordinary one is drawn into the window; where only mpv can say, both are fine here)
    if crate::engine::movie::hdr(file) == Some(false) {
        return false;
    }
    let Some(gl) = Gl::new(layer, connection) else {
        return false;
    };
    let tell = shared.clone();
    let address = |name: &CStr| gl.display.get_proc_address(name);
    let told = Box::new(move || {
        tell.lock().news = true;
        tell.changed.notify_all();
    });
    let Some(picture) = Picture::with_gl(&mpv, &address, told) else {
        return false;
    };
    let mut now = Now {
        layer,
        gl,
        picture,
        mpv: &mpv,
        drawn: None,
        shown: false,
        light: None,
    };
    now.mean(true, shared.lock().light.clone());
    if !shared.lock().stop {
        mpv.play(file);
    }
    now.until_the_end(shared, ready);
    // (what it draws with ends first, while its OpenGL is there; the last picture stays until the
    // window has closed its hole)
    let Now { gl, picture, .. } = now;
    drop(picture);
    let until = Instant::now() + Duration::from_millis(700);
    let a = shared.lock();
    let left = until.saturating_duration_since(Instant::now());
    let mut a = (shared.changed)
        .wait_timeout_while(a, left, |a| a.at.is_some())
        .unwrap_or_else(|e| e.into_inner())
        .0;
    layer.surface.attach(None, 0, 0);
    layer.surface.commit();
    let _ = connection.flush();
    a.done = a.asked;
    drop(a);
    shared.changed.notify_all();
    gl.end();
    true
}

struct Now<'a> {
    layer: &'a Layer,
    gl: Gl,
    picture: Picture,
    mpv: &'a Mpv,
    /// The picture mpv draws into, and how big that is.
    drawn: Option<(glow::Texture, glow::Framebuffer, (u32, u32))>,
    shown: bool,
    /// How the light is meant, as mpv and the desktop have been told: HDR up to so bright, or as usual.
    light: Option<Option<u32>>,
}

impl Now<'_> {
    /// The same for mpv and the desktop: what's drawn is HDR, up to that bright; or as in the window.
    fn mean(&mut self, hdr: bool, light: Option<(u32, WpImageDescriptionV1)>) -> bool {
        let to = light.as_ref().filter(|_| hdr).map(|(top, _)| *top);
        if self.light == Some(to) {
            return false;
        }
        self.light = Some(to);
        // (10000: nothing is toned down here)
        let (curve, colours, peak) = match to {
            Some(_) => ("pq", "bt.2020", "10000"),
            None => ("auto", "auto", "auto"),
        };
        for (what, how) in [
            ("target-trc", curve),
            ("target-prim", colours),
            ("target-peak", peak),
        ] {
            self.mpv.command(&["set", what, how]);
        }
        match light.filter(|_| hdr) {
            Some((_, l)) => {
                (self.layer.colours).set_image_description(&l, RenderIntent::Perceptual);
            }
            None => self.layer.colours.unset_image_description(),
        }
        true
    }

    fn until_the_end(&mut self, shared: &Shared, ready: impl Fn(bool)) {
        let (mut seen, mut some, mut told) = (0, false, false);
        let mut last = None;
        loop {
            let (at, size, hdr, light, asked) = {
                let a = shared.lock();
                let long = Duration::from_millis(500);
                let mut a = (shared.changed)
                    .wait_timeout_while(a, long, |a| !a.stop && !a.news && a.asked == seen)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
                if a.stop {
                    return;
                }
                a.news = false;
                (a.at, a.size, a.hdr, a.light.clone(), a.asked)
            };
            seen = asked;
            let new = self.picture.is_new();
            some |= new;
            let other = hdr.is_some_and(|h| self.mean(h, light));
            if let (true, false, Some(hdr), Some(_)) = (some, told, hdr, size) {
                told = true;
                ready(hdr);
            }
            match (at, size) {
                (Some(at), Some(size)) if some => {
                    if new || other || !self.shown || last != Some((at, size)) {
                        last = Some((at, size));
                        self.shown |= self.draw(at, size);
                    }
                }
                (None, _) if std::mem::take(&mut self.shown) => {
                    self.layer.surface.attach(None, 0, 0);
                    self.layer.surface.commit();
                }
                _ => {}
            }
            self.gl.flush();
            let mut a = shared.lock();
            a.done = a.done.max(asked);
            drop(a);
            shared.changed.notify_all();
        }
    }

    /// The part of the video that's seen, as many dots as the screen has there.
    fn draw(&mut self, (at, scale): (Place, f32), size: (u32, u32)) -> bool {
        let Some(size) = drawn_size(&at, scale, size) else {
            return false;
        };
        let Some((from, to)) = bright::cut(&at, size.0, size.1) else {
            return false;
        };
        let dots = |v: i32| ((v as f32 * scale).round() as u32).clamp(1, MOST);
        let out = (dots(to[2]), dots(to[3]));
        let g = &self.gl;
        // SAFETY: this thread's own OpenGL, current here; everything is made and used with it only.
        unsafe {
            if self.drawn.is_none_or(|d| d.2 != size) {
                if let Some((t, f, _)) = self.drawn.take() {
                    g.gl.delete_framebuffer(f);
                    g.gl.delete_texture(t);
                }
                let Some((t, f)) = target(&g.gl, size) else {
                    return false;
                };
                self.drawn = Some((t, f, size));
            }
            let Some((texture, fbo, _)) = self.drawn else {
                return false;
            };
            (self.picture).draw_into(fbo.0.get() as i32, size.0, size.1, glow::RGB10_A2);
            let (Some(w), Some(h)) = (NonZeroU32::new(out.0), NonZeroU32::new(out.1)) else {
                return false;
            };
            g.surface.resize(&g.context, w, h);
            g.show(texture, from, size, out);
        }
        self.layer.view.set_destination(to[2], to[3]);
        self.gl.surface.swap_buffers(&self.gl.context).is_ok()
    }
}

/// As big as it's seen, never bigger than it is.
fn drawn_size(at: &Place, scale: f32, (w, h): (u32, u32)) -> Option<(u32, u32)> {
    let seen = at.photo[2].max(at.photo[3]) * scale;
    let long = w.max(h) as f32;
    if !seen.is_finite() || long < 1.0 {
        return None;
    }
    let k = (seen.max(64.0).min(MOST as f32) / long).min(1.0);
    let side = |v: u32| ((v as f32 * k).round() as u32).max(2);
    Some((side(w), side(h)))
}

/// A picture on the card with 10 bits a colour, and what's needed to draw into it.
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
        gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGB10_A2, w as i32, h as i32);
        let f = gl.create_framebuffer().ok()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(t),
            0,
        );
        let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
        gl.bind_texture(glow::TEXTURE_2D, None);
        if !whole {
            gl.delete_framebuffer(f);
            gl.delete_texture(t);
        }
        whole.then_some((t, f))
    }
}

/// OpenGL on the layer's surface.
struct Gl {
    gl: glow::Context,
    display: Display,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    connection: Connection,
    program: glow::Program,
    lines: glow::VertexArray,
    part: Option<glow::UniformLocation>,
}

impl Gl {
    fn new(layer: &Layer, connection: &Connection) -> Option<Gl> {
        let display = NonNull::new(connection.backend().display_ptr())?;
        let window = NonNull::new(layer.surface.id().as_ptr())?;
        let window = RawWindowHandle::Wayland(WaylandWindowHandle::new(window.cast()));
        let display = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(display.cast()));
        // SAFETY: the window's own connection, and a surface on it, which both outlive this
        // (`end` waits for it).
        unsafe {
            let display = Display::new(display, DisplayApiPreference::Egl).ok()?;
            let ten = ColorBufferType::Rgb {
                r_size: 10,
                g_size: 10,
                b_size: 10,
            };
            let asked = ConfigTemplateBuilder::new()
                .with_buffer_type(ten)
                .with_alpha_size(0)
                .with_depth_size(0)
                .with_stencil_size(0)
                .compatible_with_native_window(window)
                .build();
            let config = display
                .find_configs(asked)
                .ok()?
                .filter(|c| c.color_buffer_type() == Some(ten) && c.num_samples() == 0)
                .min_by_key(|c| (c.alpha_size(), c.depth_size()))?;
            // (the kind the window has, so that mpv works the same way in both)
            let context = [
                ContextApi::Gles(Some(Version::new(3, 0))),
                ContextApi::OpenGl(Some(Version::new(3, 3))),
            ]
            .into_iter()
            .find_map(|api| {
                let how = ContextAttributesBuilder::new().with_context_api(api);
                display
                    .create_context(&config, &how.build(Some(window)))
                    .ok()
            })?;
            let one = NonZeroU32::new(16)?;
            let how = SurfaceAttributesBuilder::<WindowSurface>::new().build(window, one, one);
            let surface = display.create_window_surface(&config, &how).ok()?;
            let context = context.make_current(&surface).ok()?;
            // (it never waits for the screen: mpv says when, and a hidden window has no when)
            let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);
            let gl = glow::Context::from_loader_function_cstr(|n| display.get_proc_address(n));
            let (program, part) = drawer(&gl)?;
            let lines = gl.create_vertex_array().ok()?;
            Some(Gl {
                gl,
                display,
                surface,
                context,
                connection: connection.clone(),
                program,
                lines,
                part,
            })
        }
    }

    fn flush(&self) {
        let _ = self.connection.flush();
    }

    /// A part of a picture (whose first row is its top), over the whole of the surface.
    unsafe fn show(
        &self,
        texture: glow::Texture,
        [x, y, w, h]: [f64; 4],
        size: (u32, u32),
        out: (u32, u32),
    ) {
        let gl = &self.gl;
        let (sw, sh) = (f64::from(size.0), f64::from(size.1));
        // SAFETY: plain OpenGL with the context the caller says is current.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.viewport(0, 0, out.0 as i32, out.1 as i32);
            gl.disable(glow::BLEND);
            gl.disable(glow::SCISSOR_TEST);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.uniform_4_f32(
                self.part.as_ref(),
                (x / sw) as f32,
                (y / sh) as f32,
                (w / sw) as f32,
                (h / sh) as f32,
            );
            gl.bind_vertex_array(Some(self.lines));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            // (as mpv expects to find it)
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
        }
    }

    /// (what's left on the card goes with the context)
    fn end(self) {
        let Gl {
            surface, context, ..
        } = self;
        if let Ok(context) = context.make_not_current() {
            drop(surface);
            drop(context);
        }
    }
}

/// One triangle over everything, with the texture on it.
unsafe fn drawer(gl: &glow::Context) -> Option<(glow::Program, Option<glow::UniformLocation>)> {
    let first = if gl.version().is_embedded {
        "#version 300 es\nprecision highp float;\nprecision highp sampler2D;\n"
    } else {
        "#version 330\n"
    };
    let corners = "uniform vec4 part; out vec2 at;
        void main() {
            vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
            at = part.xy + vec2(p.x, 1.0 - p.y) * part.zw;
            gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
        }";
    let dots = "uniform sampler2D picture; in vec2 at; out vec4 colour;
        void main() { colour = vec4(texture(picture, at).rgb, 1.0); }";
    // SAFETY: plain OpenGL with the context the caller says is current.
    unsafe {
        let program = gl.create_program().ok()?;
        for (kind, text) in [
            (glow::VERTEX_SHADER, corners),
            (glow::FRAGMENT_SHADER, dots),
        ] {
            let s = gl.create_shader(kind).ok()?;
            gl.shader_source(s, &format!("{first}{text}"));
            gl.compile_shader(s);
            gl.attach_shader(program, s);
            gl.delete_shader(s);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return None;
        }
        let part = gl.get_uniform_location(program, "part");
        Some((program, part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_video_says_of_its_light_is_taken_if_it_can_be() {
        assert_eq!(nits(1000.0 / 203.0), 1000);
        assert_eq!(nits(4000.0 / 203.0), 4000);
        assert_eq!(nits(600.0 / 203.0), 600);
        for odd in [0.0, 1.0, 10_000.0 / 203.0, f64::NAN, f64::INFINITY] {
            assert_eq!(nits(odd), USUAL, "{odd}");
        }
    }

    #[test]
    fn it_is_drawn_as_big_as_it_is_seen_and_no_bigger() {
        let at = |w: f32, h: f32| Place {
            photo: [0.0, 0.0, w, h],
            seen: [0.0, 0.0, 100.0, 100.0],
        };
        let whole = (3840, 2160);
        assert_eq!(
            drawn_size(&at(1920.0, 1080.0), 1.0, whole),
            Some((1920, 1080))
        );
        assert_eq!(
            drawn_size(&at(1280.0, 720.0), 1.5, whole),
            Some((1920, 1080))
        );
        assert_eq!(drawn_size(&at(9999.0, 5625.0), 1.0, whole), Some(whole));
        assert_eq!(drawn_size(&at(0.0, 0.0), 1.0, whole), Some((64, 36)));
        assert_eq!(drawn_size(&at(f32::NAN, 1.0), 1.0, (0, 0)), None);
        assert_eq!(
            drawn_size(&at(100.0, 1.0), 1.0, (20_000, 1)),
            Some((100, 2))
        );
    }
}
