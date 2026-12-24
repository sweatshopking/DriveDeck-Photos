// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HDR photos that shine: on a desktop and screen with room above white (KDE and GNOME on Wayland
//! speak the shared colour standard), the viewed photo's light goes on a layer of its own right
//! under the window, which leaves a hole there. The desktop shows it as bright as the screen can.
//! The ordinary photo fades away on top, so nothing jumps; anywhere else it simply stays.
//! Photos with colours outside sRGB go the same way on a screen that has them, however bright.

use std::cell::RefCell;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer::WlBuffer,
    wl_compositor::WlCompositor,
    wl_region::WlRegion,
    wl_registry,
    wl_shm::{self, WlShm},
    wl_shm_pool::WlShmPool,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_feedback_v1::{
        self as feedback, WpColorManagementSurfaceFeedbackV1,
    },
    wp_color_management_surface_v1::WpColorManagementSurfaceV1,
    wp_color_manager_v1::{self as manager, WpColorManagerV1},
    wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1,
    wp_image_description_info_v1::{self as info, WpImageDescriptionInfoV1},
    wp_image_description_v1::{self as description, WpImageDescriptionV1},
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

use crate::app::PhotosWindow;
use crate::engine::hdr::{Light, WHITE};

/// Less room above white than this isn't worth it: nobody would see it.
const WORTH: f32 = 1.08;

/// How much more than sRGB's colours a screen has to have. (P3 has 1.36 times as many; an ordinary
/// screen says it has a few more or less.)
const WIDE: f32 = 1.15;

/// Where red, green and blue are on the chart of all colours, in millionths, two numbers each.
type Corners = [i32; 6];

/// How many colours fit between them, in times sRGB's.
fn colours(c: &Corners) -> f32 {
    let area = |c: [f32; 6]| {
        let [rx, ry, gx, gy, bx, by] = c;
        (rx * (gy - by) + gx * (by - ry) + bx * (ry - gy)).abs()
    };
    area(c.map(|v| v as f32 / 1e6)) / area([0.64, 0.33, 0.3, 0.6, 0.15, 0.06])
}

/// What the desktop said.
#[derive(Default)]
struct Said {
    ten_bits: bool,
    parametric: bool,
    mastering: bool,
    pq: bool,
    bt2020: bool,
    perceptual: bool,
    relative: bool,
    /// What it would like has changed (another screen, its brightness...).
    changed: bool,
    white: f32,
    top: f32,
    /// The colours it describes things with, and the ones the screen really has.
    given: Option<Corners>,
    shown: Option<Corners>,
    asked: Option<WpImageDescriptionV1>,
}

/// A photo's light, where the desktop can read it.
pub struct Sheet {
    file: File,
    w: u32,
    h: u32,
    most: f32,
}

impl Sheet {
    /// Not on the window's thread: it's a big copy.
    pub fn of(l: &Light) -> Option<Sheet> {
        if l.w == 0 || l.h == 0 || l.w > 16_384 || l.h > 16_384 {
            return None;
        }
        // SAFETY: a new file in memory, whose number is only used here
        let mut file = unsafe {
            let fd = libc::memfd_create(c"photo".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return None;
            }
            File::from_raw_fd(fd)
        };
        let mut row = Vec::with_capacity(l.w as usize * 4);
        for r in l.pixels.chunks(l.w as usize) {
            row.clear();
            row.extend(r.iter().flat_map(|p| p.to_le_bytes()));
            file.write_all(&row).ok()?;
        }
        Some(Sheet {
            file,
            w: l.w,
            h: l.h,
            most: l.most,
        })
    }
}

/// Where the photo is, and the part of it that's seen, in the window's own measure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub photo: [f32; 4],
    pub seen: [f32; 4],
}

/// The part of a `w` x `h` buffer that's seen (never outside it: the desktop would end the app for
/// that), and where on the window and how big.
pub fn cut(p: &Place, w: u32, h: u32) -> Option<([f64; 4], [i32; 4])> {
    let [px, py, pw, ph] = p.photo.map(f64::from);
    let [x, y, sw, sh] = p.seen.map(|v| f64::from(v.round()));
    let fine = [px, py, pw, ph, x, y, sw, sh].iter().all(|v| v.is_finite());
    if !fine || pw < 1.0 || ph < 1.0 || sw < 1.0 || sh < 1.0 || sw > 32_768.0 || sh > 32_768.0 {
        return None;
    }
    // (whole 256ths, as they're sent)
    let part = |at: f64, long: f64, from: f64, all: f64, size: u32| {
        let size = f64::from(size);
        let a = ((at - from) / all * size * 256.0).floor() / 256.0;
        let b = ((at + long - from) / all * size * 256.0).floor() / 256.0;
        let a = a.clamp(0.0, size - 1.0);
        (a, b.clamp(a + 1.0, size) - a)
    };
    let (a, aw) = part(x, sw, px, pw, w);
    let (b, bh) = part(y, sh, py, ph, h);
    Some(([a, b, aw, bh], [x as i32, y as i32, sw as i32, sh as i32]))
}

/// A surface of its own right under the window. Clicks go to the window.
pub struct Layer {
    pub surface: WlSurface,
    pub layer: WlSubsurface,
    pub colours: WpColorManagementSurfaceV1,
    pub view: WpViewport,
}

impl Layer {
    fn new(
        (compositor, layers, views, manager): (
            &WlCompositor,
            &WlSubcompositor,
            &WpViewporter,
            &WpColorManagerV1,
        ),
        parent: &WlSurface,
        qh: &QueueHandle<Said>,
    ) -> Layer {
        let surface = compositor.create_surface(qh, ());
        let layer = layers.get_subsurface(&surface, parent, qh, ());
        layer.place_below(parent);
        let none = compositor.create_region(qh, ());
        surface.set_input_region(Some(&none));
        none.destroy();
        Layer {
            colours: manager.get_surface(&surface, qh, ()),
            view: views.get_viewport(&surface, qh, ()),
            layer,
            surface,
        }
    }

    pub fn destroy(&self) {
        self.colours.destroy();
        self.view.destroy();
        self.layer.destroy();
        self.surface.destroy();
    }
}

struct Bright {
    said: Said,
    queue: EventQueue<Said>,
    connection: Connection,
    shm: WlShm,
    compositor: WlCompositor,
    layers: WlSubcompositor,
    views: WpViewporter,
    parent: WlSurface,
    manager: WpColorManagerV1,
    feedback: WpColorManagementSurfaceFeedbackV1,
    surface: WlSurface,
    layer: WlSubsurface,
    colours: WpColorManagementSurfaceV1,
    view: WpViewport,
    /// How the light is meant, and up to how bright.
    meant: Option<(u32, WpImageDescriptionV1)>,
    now: Option<(WlBuffer, u32, u32)>,
    /// The one before: let go of when the desktop surely has the next.
    before: Option<WlBuffer>,
    /// It's on the screen, there.
    at: Option<Place>,
    shown: bool,
    room: f32,
    wide: bool,
}

thread_local!(static BRIGHT: RefCell<Option<Option<Bright>>> = const { RefCell::new(None) });

fn with<R>(ui: &PhotosWindow, f: impl FnOnce(&mut Bright) -> R) -> Option<R> {
    use slint::ComponentHandle;
    BRIGHT.with(|b| {
        let mut b = b.borrow_mut();
        // (asked once: a desktop doesn't learn it later)
        b.get_or_insert_with(|| Bright::new(ui.window()))
            .as_mut()
            .map(f)
    })
}

/// How many times brighter than white the window's screen goes. None: no HDR here.
pub fn room(ui: &PhotosWindow) -> Option<f32> {
    with(ui, |b| b.room).filter(|r| *r >= WORTH)
}

/// The window's screen shows clearly more colours than sRGB has.
pub fn wide(ui: &PhotosWindow) -> bool {
    with(ui, |b| b.wide).unwrap_or(false)
}

/// The screen isn't what it was the last time (another one, or its brightness).
pub fn changed(ui: &PhotosWindow) -> bool {
    // (never the reason to make it)
    if BRIGHT.with(|b| !matches!(*b.borrow(), Some(Some(_)))) {
        return false;
    }
    with(ui, Bright::look).unwrap_or(false)
}

/// The photo to show from the next frame on, where the window leaves its hole.
pub fn put(ui: &PhotosWindow, sheet: &Sheet) -> bool {
    with(ui, |b| b.put(sheet).is_some()).unwrap_or(false)
}

/// How far above white this screen goes, as what's drawn for it is described: in nits.
pub fn top(ui: &PhotosWindow) -> u32 {
    (room(ui).unwrap_or(1.0) * WHITE).round() as u32
}

/// One more layer, for a video, and the connection it's on.
pub fn layer(ui: &PhotosWindow) -> Option<(Layer, Connection)> {
    with(ui, |b| {
        let of = (&b.compositor, &b.layers, &b.views, &b.manager);
        let l = Layer::new(of, &b.parent, &b.queue.handle());
        (l, b.connection.clone())
    })
}

/// What such a layer's light means: PQ and BT.2020, up to `top` nits.
pub fn meaning(ui: &PhotosWindow, top: u32) -> Option<WpImageDescriptionV1> {
    with(ui, |b| b.meaning(top)).flatten()
}

/// Just before the window draws itself: what's asked here shows together with that frame.
/// `keep`: it's only covered for now, and comes back.
pub fn place(at: Option<Place>, keep: bool) {
    BRIGHT.with(|b| {
        if let Some(Some(b)) = b.borrow_mut().as_mut() {
            b.place(at, keep);
        }
    });
}

/// The window goes: before its surface does.
pub fn end() {
    BRIGHT.with(|b| *b.borrow_mut() = None);
}

impl Bright {
    fn new(window: &slint::Window) -> Option<Self> {
        let (connection, parent) = crate::blur::surface_of(window)?;
        let (globals, mut queue) = registry_queue_init::<Said>(&connection).ok()?;
        let qh = queue.handle();
        let manager: WpColorManagerV1 = globals.bind(&qh, 1..=1, ()).ok()?;
        let compositor: WlCompositor = globals.bind(&qh, 1..=4, ()).ok()?;
        let layers: WlSubcompositor = globals.bind(&qh, 1..=1, ()).ok()?;
        let views: WpViewporter = globals.bind(&qh, 1..=1, ()).ok()?;
        let shm: WlShm = globals.bind(&qh, 1..=1, ()).ok()?;
        let mut said = Said::default();
        queue.roundtrip(&mut said).ok()?;
        if !(said.ten_bits && said.parametric && said.pq && said.bt2020 && said.perceptual) {
            return None;
        }
        let feedback = manager.get_surface_feedback(&parent, &qh, ());
        let of = (&compositor, &layers, &views, &manager);
        let Layer {
            surface,
            layer,
            colours,
            view,
        } = Layer::new(of, &parent, &qh);
        said.changed = true;
        let mut b = Bright {
            said,
            queue,
            connection,
            shm,
            compositor,
            layers,
            views,
            parent,
            manager,
            feedback,
            surface,
            layer,
            colours,
            view,
            meant: None,
            now: None,
            before: None,
            at: None,
            shown: false,
            room: 1.0,
            wide: false,
        };
        b.look();
        Some(b)
    }

    /// Asks again what the screen can do, if the desktop said that changed. True: it's different.
    fn look(&mut self) -> bool {
        // (for checks, whose made-up screen has no room above white)
        #[cfg(feature = "shots")]
        if let Some(r) = std::env::var("DDP_ROOM").ok().and_then(|v| v.parse().ok()) {
            self.said.changed = false;
            let new = self.room != r;
            self.room = r;
            self.wide = std::env::var_os("DDP_WIDE").is_some();
            return new;
        }
        let _ = self.queue.dispatch_pending(&mut self.said);
        if !std::mem::take(&mut self.said.changed) {
            return false;
        }
        (self.said.white, self.said.top) = (0.0, 0.0);
        (self.said.given, self.said.shown) = (None, None);
        self.said.asked = Some(self.feedback.get_preferred(&self.queue.handle(), ()));
        // (the answer, and then what's in it)
        for _ in 0..3 {
            if self.said.asked.is_none() || self.queue.roundtrip(&mut self.said).is_err() {
                break;
            }
        }
        if let Some(d) = self.said.asked.take() {
            d.destroy();
        }
        let room = match (self.said.white, self.said.top) {
            (w, t) if w > 0.0 && t > w => (t / w).min(WHITE / 4.0),
            _ => 1.0,
        };
        // (without a word on how bright it goes, the desktop would make room for light it hasn't)
        let wide = (self.said.relative || self.said.mastering)
            && (self.said.shown.or(self.said.given)).is_some_and(|c| colours(&c) >= WIDE);
        let new = (room / self.room - 1.0).abs() > 0.05;
        if new {
            self.room = room;
        }
        std::mem::replace(&mut self.wide, wide) != wide || new
    }

    /// PQ and BT.2020, up to `top` nits.
    fn meaning(&mut self, top: u32) -> Option<WpImageDescriptionV1> {
        let qh = self.queue.handle();
        let c = self.manager.create_parametric_creator(&qh, ());
        c.set_tf_named(manager::TransferFunction::St2084Pq);
        c.set_primaries_named(manager::Primaries::Bt2020);
        if self.said.mastering {
            c.set_mastering_luminance(0, top);
        }
        let d = c.create(&qh, Ready::default());
        self.queue.roundtrip(&mut self.said).ok()?;
        let ready = &d.data::<Ready>()?.0;
        if !ready.load(std::sync::atomic::Ordering::Acquire) {
            d.destroy();
            return None;
        }
        Some(d)
    }

    fn put(&mut self, s: &Sheet) -> Option<()> {
        let qh = self.queue.handle();
        // (told in steps, so most photos share one)
        let bright = s.most > 1.0;
        let top = if bright {
            (((s.most * WHITE / 100.0).ceil() * 100.0) as u32).clamp(300, 10_000)
        } else {
            // (up to white and no further: nothing in it has to be made darker to fit)
            WHITE as u32
        };
        if self.meant.as_ref().is_none_or(|(t, _)| *t != top) {
            let d = self.meaning(top)?;
            let how = if !bright && self.said.relative {
                manager::RenderIntent::Relative
            } else {
                manager::RenderIntent::Perceptual
            };
            self.colours.set_image_description(&d, how);
            if let Some((_, old)) = self.meant.replace((top, d)) {
                old.destroy();
            }
        }
        let (w, h) = (s.w as i32, s.h as i32);
        let pool = self.shm.create_pool(s.file.as_fd(), w * h * 4, &qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Xrgb2101010, &qh, ());
        pool.destroy();
        if let Some(b) = self.before.take() {
            b.destroy();
        }
        self.before = self.now.replace((buffer, s.w, s.h)).map(|n| n.0);
        // (attached with its place, in `place`)
        self.at = None;
        Some(())
    }

    fn place(&mut self, at: Option<Place>, keep: bool) {
        let _ = self.queue.dispatch_pending(&mut self.said);
        let there = match (&self.now, &at) {
            (Some((_, w, h)), Some(p)) => cut(p, *w, *h),
            _ => None,
        };
        let (Some((from, to)), Some((buffer, ..))) = (there, &self.now) else {
            if std::mem::take(&mut self.shown) {
                self.surface.attach(None, 0, 0);
                self.surface.commit();
            }
            self.at = None;
            if !keep && let Some((b, ..)) = self.now.take() {
                // (the desktop has it until this frame: let go of with the next photo)
                if let Some(old) = self.before.replace(b) {
                    old.destroy();
                }
            }
            return;
        };
        if self.at == at {
            return;
        }
        if self.at.is_none() {
            self.surface.attach(Some(buffer), 0, 0);
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
            self.shown = true;
        }
        self.layer.set_position(to[0], to[1]);
        self.view.set_source(from[0], from[1], from[2], from[3]);
        self.view.set_destination(to[2], to[3]);
        self.surface.commit();
        self.at = at;
    }
}

impl Drop for Bright {
    fn drop(&mut self) {
        self.colours.destroy();
        self.view.destroy();
        self.layer.destroy();
        self.surface.destroy();
        self.feedback.destroy();
        let _ = self.connection.flush();
    }
}

/// Whether a description of colours is ready to be used.
#[derive(Default)]
struct Ready(std::sync::atomic::AtomicBool);

impl Dispatch<WpImageDescriptionV1, Ready> for Said {
    fn event(
        _: &mut Self,
        _: &WpImageDescriptionV1,
        event: description::Event,
        ready: &Ready,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let description::Event::Ready { .. } = event {
            ready.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

/// The one the desktop would like.
impl Dispatch<WpImageDescriptionV1, ()> for Said {
    fn event(
        s: &mut Self,
        d: &WpImageDescriptionV1,
        event: description::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            description::Event::Ready { .. } => {
                d.get_information(qh, ());
            }
            description::Event::Failed { .. } => {
                d.destroy();
                s.asked = None;
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for Said {
    fn event(
        s: &mut Self,
        _: &WpImageDescriptionInfoV1,
        event: info::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            info::Event::Luminances { reference_lum, .. } => s.white = reference_lum as f32,
            info::Event::TargetLuminance { max_lum, .. } => s.top = max_lum as f32,
            info::Event::Primaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                ..
            } => s.given = Some([r_x, r_y, g_x, g_y, b_x, b_y]),
            info::Event::TargetPrimaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                ..
            } => s.shown = Some([r_x, r_y, g_x, g_y, b_x, b_y]),
            info::Event::Done => {
                if let Some(d) = s.asked.take() {
                    d.destroy();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for Said {
    fn event(
        s: &mut Self,
        _: &WpColorManagementSurfaceFeedbackV1,
        event: feedback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let feedback::Event::PreferredChanged { .. } = event {
            s.changed = true;
        }
    }
}

impl Dispatch<WpColorManagerV1, ()> for Said {
    fn event(
        s: &mut Self,
        _: &WpColorManagerV1,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use manager::{Event, Feature, Primaries, RenderIntent, TransferFunction};
        match event {
            Event::SupportedFeature {
                feature: WEnum::Value(f),
            } => match f {
                Feature::Parametric => s.parametric = true,
                Feature::SetMasteringDisplayPrimaries => s.mastering = true,
                _ => {}
            },
            Event::SupportedTfNamed {
                tf: WEnum::Value(TransferFunction::St2084Pq),
            } => s.pq = true,
            Event::SupportedPrimariesNamed {
                primaries: WEnum::Value(Primaries::Bt2020),
            } => s.bt2020 = true,
            Event::SupportedIntent {
                render_intent: WEnum::Value(RenderIntent::Perceptual),
            } => s.perceptual = true,
            Event::SupportedIntent {
                render_intent: WEnum::Value(RenderIntent::Relative),
            } => s.relative = true,
            _ => {}
        }
    }
}

impl Dispatch<WlShm, ()> for Said {
    fn event(
        s: &mut Self,
        _: &WlShm,
        event: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_shm::Event::Format {
            format: WEnum::Value(wl_shm::Format::Xrgb2101010),
        } = event
        {
            s.ten_bits = true;
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Said {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Said: ignore WlCompositor);
delegate_noop!(Said: ignore WlSubcompositor);
delegate_noop!(Said: ignore WlSubsurface);
delegate_noop!(Said: ignore WlSurface);
delegate_noop!(Said: ignore WlRegion);
delegate_noop!(Said: ignore WlShmPool);
delegate_noop!(Said: ignore WlBuffer);
delegate_noop!(Said: ignore WpViewporter);
delegate_noop!(Said: ignore WpViewport);
delegate_noop!(Said: ignore WpColorManagementSurfaceV1);
delegate_noop!(Said: ignore WpImageDescriptionCreatorParamsV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_a_screen_with_more_colours() {
        let srgb = [640_000, 330_000, 300_000, 600_000, 150_000, 60_000];
        assert!((colours(&srgb) - 1.0).abs() < 1e-3);
        let p3 = [680_000, 320_000, 265_000, 690_000, 150_000, 60_000];
        assert!((1.3..1.4).contains(&colours(&p3)));
        // (an ordinary one as it describes itself, and one that says nothing useful)
        let office = [651_000, 338_000, 304_000, 618_000, 152_000, 58_000];
        assert!(colours(&office) < WIDE);
        assert!(colours(&[0; 6]) < WIDE);
    }

    #[test]
    fn never_asks_for_more_than_there_is() {
        let whole = Place {
            photo: [100.0, 50.0, 800.0, 600.0],
            seen: [100.0, 50.0, 800.0, 600.0],
        };
        let (from, to) = cut(&whole, 1600, 1200).unwrap();
        assert_eq!(from, [0.0, 0.0, 1600.0, 1200.0]);
        assert_eq!(to, [100, 50, 800, 600]);
        // zoomed in twice, the left half of it seen
        let near = Place {
            photo: [0.0, 0.0, 1600.0, 1200.0],
            seen: [0.0, 0.0, 800.0, 1200.0],
        };
        assert_eq!(cut(&near, 1600, 1200).unwrap().0, [0.0, 0.0, 800.0, 1200.0]);
        // anything at all: inside, and at least a pixel
        let odd = [-3000.0, -7.3, -0.4, 0.0, 0.6, 1.0, 13.7, 999.9, 5000.1];
        for x in odd {
            for w in odd {
                for (bw, bh) in [(1, 1), (3, 2), (2560, 1440)] {
                    let p = Place {
                        photo: [x, x, w, w * 0.7],
                        seen: [w, x, 700.0, 500.4],
                    };
                    if let Some(([a, b, c, d], to)) = cut(&p, bw, bh) {
                        assert!(a >= 0.0 && b >= 0.0 && c >= 1.0 && d >= 1.0);
                        assert!(a + c <= f64::from(bw) && b + d <= f64::from(bh), "{p:?}");
                        assert!(to[2] > 0 && to[3] > 0);
                    }
                }
            }
        }
        let bad = Place {
            photo: [f32::NAN; 4],
            ..whole
        };
        assert!(cut(&bad, 10, 10).is_none());
    }
}
