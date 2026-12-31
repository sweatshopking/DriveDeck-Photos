// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Photos gets for itself: newer versions, and the whole world's list of places.

use super::*;
use crate::engine::fetch::{self, File};
use crate::update::{self, News};
use drivedeck_core::tr;

/// Beaches, parks and landmarks everywhere, made by tools/make-places.py. It stays at this link
/// for as long as the sum here is its sum: a newer list gets a link of its own.
const WORLD: File = File {
    name: "places-world.ddp",
    link: "https://github.com/sweatshopking/DriveDeck-Photos/releases/download/places-1/places-world.ddp",
    sum: "ecaec4affa8fcd000c5e6efa958dd2719a4c4896fb5d1ee1392b1a7cbd3f395f",
    size: 97_042_790,
};

static WANTED: AtomicBool = AtomicBool::new(false);
static FETCHING: AtomicBool = AtomicBool::new(false);

pub(super) fn connect(ui: &PhotosWindow) {
    let g = ui.global::<G>();
    g.set_version(env!("CARGO_PKG_VERSION").into());
    g.set_on(!crate::settings::load().no_updates);
    g.set_world(crate::places::world_file().exists());
    // (one that isn't Photos' to update has no switch for it)
    std::thread::spawn(|| {
        let ours = update::way().is_some() || pretended().is_some();
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| ui.global::<G>().set_ours(ours));
        });
    });
    match pretended() {
        Some(v) => {
            slint::Timer::single_shot(std::time::Duration::from_secs(3), move || {
                with(|_, ui| news(ui, News::Out(v)));
            });
        }
        None => update::watch(say),
    }
    g.on_turn(|| {
        with(|_, ui| {
            let mut st = crate::settings::load();
            st.no_updates = !st.no_updates;
            crate::settings::save(&st);
            ui.global::<G>().set_on(!st.no_updates);
        });
    });
    g.on_update(|| update::now(say));
    g.on_page(|| {
        std::thread::spawn(|| crate::desktop::open_link(update::PAGE));
    });
    g.on_turn_world(|| {
        with(|_, ui| turn_world(ui));
    });
}

/// A version a check of the window's looks makes up.
fn pretended() -> Option<String> {
    #[cfg(feature = "shots")]
    return std::env::var("DDP_NEWS").ok();
    #[cfg(not(feature = "shots"))]
    None
}

fn say(n: News) {
    let _ = slint::invoke_from_event_loop(move || {
        with(|_, ui| news(ui, n));
    });
}

fn news(ui: &PhotosWindow, n: News) {
    let g = ui.global::<G>();
    g.set_working(n == News::Working);
    let text = match n {
        News::Out(v) => {
            g.set_out(v.as_str().into());
            tr!("Photos {} is out", v)
        }
        News::Ready(v) => {
            g.set_out("".into());
            g.set_ready(v.as_str().into());
            tr!(
                "Photos {} is ready. It's there the next time you open Photos",
                v
            )
        }
        News::Closing(v) => {
            g.set_out("".into());
            // (as if the window was closed by hand: how big it was is kept)
            let w = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(1500), move || {
                if let Some(ui) = w.upgrade() {
                    ui.window()
                        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
                }
                let _ = slint::quit_event_loop();
            });
            tr!(
                "Photos {} is being installed. This window closes, and opens again by itself",
                v
            )
        }
        News::Working => tr!("Getting the new version…"),
        // (it's still offered in Options)
        News::Stopped => String::new(),
        News::Problem(why) => why,
    };
    g.set_note(text.as_str().into());
    ui.set_note_undo(false);
    ui.set_note(text.into());
}

fn turn_world(ui: &PhotosWindow) {
    let g = ui.global::<G>();
    g.set_world_problem("".into());
    let file = crate::places::world_file();
    if FETCHING.load(Ordering::Acquire) {
        // (it stops at the next piece that comes)
        WANTED.store(false, Ordering::Release);
        return;
    }
    if g.get_world() {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                g.set_world_problem(tr!("It couldn't be removed: {}", e).into());
            }
            _ => {
                g.set_world(false);
                name_places();
            }
        }
        return;
    }
    WANTED.store(true, Ordering::Release);
    FETCHING.store(true, Ordering::Release);
    g.set_world_far(0.0);
    std::thread::spawn(move || {
        let mut said = 0.0;
        let done = file.parent().ok_or_else(String::new).and_then(|dir| {
            fetch::fetch(dir, &[WORLD], &tr!("the list of places"), &mut |far| {
                if far - said >= 0.01 {
                    said = far;
                    let _ = slint::invoke_from_event_loop(move || {
                        with(|_, ui| ui.global::<G>().set_world_far(far));
                    });
                }
                WANTED.load(Ordering::Acquire)
            })
        });
        FETCHING.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                let g = ui.global::<G>();
                g.set_world_far(-1.0);
                g.set_world(crate::places::world_file().exists());
                if let Err(why) = done {
                    g.set_world_problem(why.into());
                }
            });
            name_places();
        });
    });
}
