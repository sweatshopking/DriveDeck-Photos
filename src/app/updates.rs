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
    g.set_world_on(g.get_world() || !crate::settings::load().no_world);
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

/// Is the list wanted, and not there? (One of another size is from before: there's a newer one.)
fn lacks_world(st: &crate::settings::Settings, dir: &std::path::Path, list: &File) -> bool {
    !st.no_world && !st.offline && !fetch::has(dir, list)
}

/// The list comes by itself, a while after Photos opened, without a word; if it can't now, it's tried
/// again later. Not over a connection that's paid for by how much goes through it.
pub(super) fn world_by_itself() {
    std::thread::spawn(|| {
        let file = crate::places::world_file();
        let Some(dir) = file.parent() else { return };
        const SOON: std::time::Duration = std::time::Duration::from_secs(30 * 60);
        let (mut wait, mut again) = (std::time::Duration::from_secs(20), SOON);
        loop {
            std::thread::sleep(wait);
            wait = SOON;
            if CLOSED.load(Ordering::Acquire) {
                return;
            }
            if lacks_world(&crate::settings::load(), dir, &WORLD)
                && !crate::glance::metered()
                && !FETCHING.swap(true, Ordering::AcqRel)
            {
                WANTED.store(true, Ordering::Release);
                // (turned off just now)
                if lacks_world(&crate::settings::load(), dir, &WORLD) {
                    get_world(dir, true);
                    // (it starts from nothing each time: one that never gets through isn't to be
                    // fetched all day)
                    wait = again;
                    again = (again * 2).min(SOON * 48);
                } else {
                    FETCHING.store(false, Ordering::Release);
                }
            }
        }
    });
}

fn turn_world(ui: &PhotosWindow) {
    let g = ui.global::<G>();
    g.set_world_problem("".into());
    let mut st = crate::settings::load();
    let file = crate::places::world_file();
    let on = g.get_world_on();
    if on && file.exists() {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return g.set_world_problem(tr!("It couldn't be removed: {}", e).into());
            }
            _ => {
                g.set_world(false);
                name_places();
            }
        }
    }
    st.no_world = on;
    crate::settings::save(&st);
    g.set_world_on(!on);
    WANTED.store(!on, Ordering::Release);
    // (one that's still coming goes on, or stops at its next piece)
    if on || FETCHING.swap(true, Ordering::AcqRel) {
        return;
    }
    g.set_world_far(0.0);
    std::thread::spawn(move || {
        if let Some(dir) = file.parent() {
            get_world(dir, false);
        }
    });
}

/// Fetches it, and names the places anew. `quiet`: nobody asked for it, so nobody hears what's wrong.
fn get_world(dir: &std::path::Path, quiet: bool) {
    let (mut said, mut may) = (-1.0, true);
    let done = fetch::fetch(dir, &[WORLD], &tr!("the list of places"), &mut |far| {
        if far - said >= 0.01 {
            said = far;
            // (set to stay offline meanwhile, or on a phone's connection now)
            may = crate::settings::online() && !(quiet && crate::glance::metered());
            let _ = slint::invoke_from_event_loop(move || {
                with(|_, ui| ui.global::<G>().set_world_far(far));
            });
        }
        may && WANTED.load(Ordering::Acquire) && !CLOSED.load(Ordering::Acquire)
    });
    FETCHING.store(false, Ordering::Release);
    let _ = slint::invoke_from_event_loop(move || {
        with(|_, ui| {
            let g = ui.global::<G>();
            g.set_world_far(-1.0);
            g.set_world(crate::places::world_file().exists());
            if let Err(why) = done
                && !quiet
            {
                g.set_world_problem(why.into());
            }
        });
        name_places();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::io::{Read, Write};

    /// A list on a server of its own, which sends `sent` of it.
    fn list(sent: &'static [u8]) -> File {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let link = format!("http://{}/a", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut s in server.incoming().flatten() {
                let _ = s.read(&mut [0; 1024]);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n");
                let _ = s.write_all(sent);
            }
        });
        File {
            name: "list.ddp",
            link: Box::leak(link.into_boxed_str()),
            sum: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            size: 4,
        }
    }

    #[test]
    fn the_list_comes_by_itself_unless_it_is_there_or_turned_off() {
        let d = tempfile::tempdir().unwrap();
        let (st, l) = (Settings::default(), list(b"test"));
        assert!(lacks_world(&st, d.path(), &l), "missing after an update");
        let off = Settings {
            no_world: true,
            ..Settings::default()
        };
        let offline = Settings {
            offline: true,
            ..Settings::default()
        };
        assert!(!lacks_world(&off, d.path(), &l) && !lacks_world(&offline, d.path(), &l));
        assert_eq!(fetch::fetch(d.path(), &[&l], "", &mut |_| true), Ok(()));
        assert!(!lacks_world(&st, d.path(), &l), "there already");
        // an older one, of another size
        std::fs::write(d.path().join(l.name), b"old").unwrap();
        assert!(lacks_world(&st, d.path(), &l));
    }

    #[test]
    fn a_list_that_was_cut_off_or_never_came_is_none() {
        let d = tempfile::tempdir().unwrap();
        let st = Settings::default();
        // (half of it, something else, and nobody there)
        let gone = File {
            link: "http://127.0.0.1:1/a",
            ..list(b"")
        };
        for l in [list(b"te"), list(b"tess"), gone] {
            assert!(fetch::fetch(d.path(), &[&l], "", &mut |_| true).is_err());
            assert!(lacks_world(&st, d.path(), &l), "it's tried again");
        }
        // turned off, or closed, halfway
        let l = list(b"test");
        assert_eq!(fetch::fetch(d.path(), &[&l], "", &mut |_| false), Ok(()));
        assert!(lacks_world(&st, d.path(), &l));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0, "no halves");
    }
}
