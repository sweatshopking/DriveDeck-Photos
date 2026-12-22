// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Asks the desktop to blur what's behind the window (ext-background-effect, the shared standard
//! KWin offers now, or KDE's own older one on versions before that). Where the desktop can't, the
//! window stays solid and the photos' own light stands in for the glass. Nothing on the screen is ever read: the
//! desktop does the blurring, and Photos never sees the result.

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_region, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::ext::background_effect::v1::client::{
    ext_background_effect_manager_v1::{self as manager, ExtBackgroundEffectManagerV1},
    ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
};
use wayland_protocols_plasma::blur::client::{
    org_kde_kwin_blur::OrgKdeKwinBlur, org_kde_kwin_blur_manager::OrgKdeKwinBlurManager,
};

/// What the desktop said it can do.
#[derive(Default)]
struct Can {
    blur: bool,
}

enum Effect {
    Shared(ExtBackgroundEffectSurfaceV1),
    /// KDE's older one: a blur is made and taken away for the window.
    Kde(OrgKdeKwinBlurManager, wl_surface::WlSurface),
}

/// The window's blur. Kept as long as the window: letting go of it takes the blur away.
pub struct Blur {
    can: Can,
    queue: EventQueue<Can>,
    connection: Connection,
    compositor: wl_compositor::WlCompositor,
    effect: Effect,
}

/// The window's own connection to the desktop, and its surface. None: no window yet, or not Wayland.
pub(crate) fn surface_of(window: &slint::Window) -> Option<(Connection, wl_surface::WlSurface)> {
    let handle = window.window_handle();
    let RawWindowHandle::Wayland(w) = handle.window_handle().ok()?.as_raw() else {
        return None;
    };
    let RawDisplayHandle::Wayland(d) = handle.display_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: the toolkit's own live connection and surface, used on its thread. Both outlive
    // this: it's dropped with the app's state, before the window is.
    let backend = unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let id = unsafe {
        ObjectId::from_ptr(
            wl_surface::WlSurface::interface(),
            w.surface.as_ptr().cast(),
        )
    }
    .ok()?;
    let surface = wl_surface::WlSurface::from_id(&connection, id).ok()?;
    Some((connection, surface))
}

impl Blur {
    /// None when there's no window yet, it isn't on Wayland, or the desktop has no such effect.
    pub fn new(window: &slint::Window) -> Option<Self> {
        let (connection, surface) = surface_of(window)?;
        let (globals, mut queue) = registry_queue_init::<Can>(&connection).ok()?;
        let qh = queue.handle();
        let compositor = globals.bind(&qh, 1..=1, ()).ok()?;
        let mut can = Can::default();
        let shared = globals.bind::<ExtBackgroundEffectManagerV1, _, _>(&qh, 1..=1, ());
        let effect = match shared {
            Ok(m) => Effect::Shared(m.get_background_effect(&surface, &qh, ())),
            Err(_) => {
                // (KWin only offers this one while its blur is on)
                let m = globals.bind(&qh, 1..=1, ()).ok()?;
                can.blur = true;
                Effect::Kde(m, surface)
            }
        };
        queue.roundtrip(&mut can).ok()?;
        Some(Blur {
            can,
            queue,
            connection,
            compositor,
            effect,
        })
    }

    /// Whether the desktop blurs right now (it can stop: effects switched off, for one).
    pub fn works(&mut self) -> bool {
        let _ = self.queue.dispatch_pending(&mut self.can);
        self.can.blur
    }

    /// The whole window, or none of it. Shows with the next frame.
    pub fn set(&self, on: bool) {
        if on {
            let r = self.compositor.create_region(&self.queue.handle(), ());
            // (cut to the window's size by the desktop, so a resize needs nothing)
            r.add(0, 0, 1 << 20, 1 << 20);
            match &self.effect {
                Effect::Shared(e) => e.set_blur_region(Some(&r)),
                Effect::Kde(m, surface) => {
                    let b = m.create(surface, &self.queue.handle(), ());
                    b.set_region(Some(&r));
                    b.commit();
                    b.release();
                }
            }
            r.destroy();
        } else {
            match &self.effect {
                Effect::Shared(e) => e.set_blur_region(None),
                Effect::Kde(m, surface) => m.unset(surface),
            }
        }
        let _ = self.connection.flush();
    }
}

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Can {
    fn event(
        can: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let manager::Event::Capabilities { flags } = event {
            can.blur = matches!(flags, WEnum::Value(f) if f.contains(manager::Capability::Blur));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Can {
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

delegate_noop!(Can: ignore wl_compositor::WlCompositor);
delegate_noop!(Can: ignore wl_region::WlRegion);
delegate_noop!(Can: ignore ExtBackgroundEffectSurfaceV1);
delegate_noop!(Can: ignore OrgKdeKwinBlurManager);
delegate_noop!(Can: ignore OrgKdeKwinBlur);
