// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The slideshow: what's in the timeline now, from the photo it starts at, over the whole screen.
//! The next photo is read before it's needed, so it comes in without a wait.

use std::time::Duration;

use super::*;
use drivedeck_core::tr;

#[derive(Default)]
pub(super) struct Show {
    ids: Vec<i64>,
    at: usize,
    /// Goes up with every change, so what was asked for earlier can't come in late.
    turn: u64,
    /// The one after this, read already.
    next: Option<(i64, SharedPixelBuffer<Rgba8Pixel>)>,
    /// A video is playing: it goes on when that ends.
    plays: bool,
    /// All of them were shown once.
    round: bool,
    /// The window was full already.
    was_full: bool,
}

pub(super) fn set_seconds(ui: &PhotosWindow, st: &crate::settings::Settings) {
    ui.global::<S>()
        .set_seconds(st.slide_seconds.unwrap_or(5) as i32);
}

pub(super) fn connect(ui: &PhotosWindow) {
    let g = ui.global::<S>();
    set_seconds(ui, &crate::settings::load());
    g.on_start(|id| {
        with(|s, ui| start(s, ui, i64::from(id)));
    });
    g.on_stop(|| {
        with(stop);
    });
    g.on_toggle(|| {
        with(|s, ui| {
            let g = ui.global::<S>();
            let on = !g.get_running();
            g.set_running(on);
            if s.show.plays {
                crate::player::pause(!on);
            } else if on {
                wait(s, ui);
            }
        });
    });
    g.on_step(|by| {
        with(|s, ui| step(s, ui, by as isize));
    });
    g.on_set_seconds(|n| {
        with(|s, ui| {
            ui.global::<S>().set_seconds(n);
            let mut st = crate::settings::load();
            st.slide_seconds = u32::try_from(n).ok();
            crate::settings::save(&st);
            wait(s, ui);
        });
    });
}

/// From this photo on; with several picked, only those.
fn start(s: &mut State, ui: &PhotosWindow, id: i64) {
    let picked = s.selected.len() > 1 && !ui.get_viewing();
    s.show.ids = s
        .items
        .iter()
        .map(|i| i.id)
        .filter(|i| !picked || s.selected.contains(i))
        .collect();
    if s.show.ids.is_empty() {
        return;
    }
    // (none said: from what's on screen)
    let id = if id > 0 {
        id
    } else {
        let on_screen = s.layout.tiles.iter().find(|t| t.y + t.h > s.scroll);
        on_screen.map_or(0, |t| s.items[t.index].id)
    };
    s.show.at = s.show.ids.iter().position(|i| *i == id).unwrap_or(0);
    s.show.next = None;
    s.show.round = false;
    s.show.was_full = ui.window().is_fullscreen();
    crate::player::close(ui);
    let g = ui.global::<S>();
    g.set_a(Image::default());
    g.set_b(Image::default());
    g.set_second(false);
    g.set_running(true);
    g.set_on(true);
    if !s.show.was_full {
        ui.window().set_fullscreen(true);
        ui.set_full(true);
    }
    crate::desktop::awake(true);
    show_now(s, ui);
}

pub(super) fn stop(s: &mut State, ui: &PhotosWindow) {
    let g = ui.global::<S>();
    if !g.get_on() {
        return;
    }
    s.show.turn += 1;
    s.show.next = None;
    s.show.plays = false;
    crate::player::close(ui);
    crate::desktop::awake(false);
    g.set_on(false);
    g.set_running(false);
    g.set_a(Image::default());
    g.set_b(Image::default());
    if !s.show.was_full {
        ui.window().set_fullscreen(false);
        ui.set_full(false);
    }
    // (in the viewer: the photo it got to)
    let id = s.show.ids.get(s.show.at).copied();
    if let (Some(_), Some(i)) = (s.viewing, s.items.iter().position(|i| Some(i.id) == id)) {
        super::open(s, ui, i);
    }
}

/// It starts over after the last one: was everything shown once?
pub(super) fn went_round(s: &State) -> bool {
    s.show.round
}

fn step(s: &mut State, ui: &PhotosWindow, by: isize) {
    if !ui.global::<S>().get_on() || s.show.ids.is_empty() {
        return;
    }
    let n = s.show.ids.len() as isize;
    s.show.round |= s.show.at as isize + by >= n;
    s.show.at = (s.show.at as isize + by).rem_euclid(n) as usize;
    show_now(s, ui);
}

fn file(s: &State, id: i64) -> Option<(PathBuf, bool)> {
    let i = s.items.iter().find(|i| i.id == id)?;
    Some((s.roots.get(&i.account)?.join(&i.path), i.video))
}

/// As big as the screen, no bigger.
fn read(file: &std::path::Path, video: bool, most: u32) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    // (one that's only online: a photo is fetched; a video shows its preview till it plays)
    let far = if file.exists() {
        None
    } else {
        crate::online::far(file)
    };
    let img = if let (Some(far), true) = (&far, video) {
        image::open(crate::online::preview(far).ok()?)
            .ok()?
            .into_rgba8()
    } else if video {
        crate::engine::mpv::still(file, most).ok()?
    } else {
        let img = match &far {
            Some(_) => thumbs::decode(&crate::online::here(file).ok()?)?,
            None => thumbs::decode(file)?,
        };
        if img.width().max(img.height()) > most {
            img.resize(most, most, imageops::FilterType::Triangle)
        } else {
            img
        }
        .into_rgba8()
    };
    Some(SharedPixelBuffer::clone_from_slice(
        img.as_raw(),
        img.width(),
        img.height(),
    ))
}

fn most(ui: &PhotosWindow) -> u32 {
    let size = ui.window().size();
    size.width.max(size.height).clamp(1280, 3840)
}

fn show_now(s: &mut State, ui: &PhotosWindow) {
    s.show.turn += 1;
    s.show.plays = false;
    crate::player::close(ui);
    crate::desktop::awake(true);
    let (turn, id) = (s.show.turn, s.show.ids[s.show.at]);
    ui.global::<S>()
        .set_line(tr!("{} of {}", s.show.at + 1, s.show.ids.len()).into());
    if let Some((of, buf)) = s.show.next.take()
        && of == id
    {
        return bring_in(s, ui, Some(buf));
    }
    let Some((file, video)) = file(s, id) else {
        return bring_in(s, ui, None);
    };
    let most = most(ui);
    std::thread::spawn(move || {
        let buf = carefully(|| read(&file, video, most)).ok().flatten();
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if s.show.turn == turn {
                    bring_in(s, ui, buf);
                }
            });
        });
    });
}

/// The photo comes in over the last one, and the one after it is read.
fn bring_in(s: &mut State, ui: &PhotosWindow, buf: Option<SharedPixelBuffer<Rgba8Pixel>>) {
    let turn = s.show.turn;
    let Some(buf) = buf else {
        // (one that can't be shown is passed over; not in a rush, should it be all of them)
        slint::Timer::single_shot(Duration::from_millis(400), move || {
            with(|s, ui| {
                if s.show.turn == turn && ui.global::<S>().get_running() {
                    step(s, ui, 1);
                }
            });
        });
        return;
    };
    let g = ui.global::<S>();
    let second = !g.get_second();
    let id = s.show.ids[s.show.at];
    let (file_now, video) = match file(s, id) {
        Some(f) => f,
        None => (PathBuf::new(), false),
    };
    if second {
        g.set_b(Image::from_rgba8(buf));
        g.set_second_video(video);
    } else {
        g.set_a(Image::from_rgba8(buf));
        g.set_first_video(video);
    }
    g.set_second(second);
    if video {
        s.show.plays = true;
        super::motion_from(file_now, false, move |s| s.show.turn == turn);
    } else {
        wait(s, ui);
    }
    let after = s.show.ids[(s.show.at + 1) % s.show.ids.len()];
    if after == id {
        return;
    }
    let Some((file, video)) = file(s, after) else {
        return;
    };
    let most = most(ui);
    std::thread::spawn(move || {
        let Some(buf) = carefully(|| read(&file, video, most)).ok().flatten() else {
            return;
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, _| {
                if s.show.turn >= turn && s.show.ids.get(s.show.at) != Some(&after) {
                    s.show.next = Some((after, buf));
                }
            });
        });
    });
}

/// Its time on screen, then the next one.
fn wait(s: &mut State, ui: &PhotosWindow) {
    if s.show.plays {
        return;
    }
    s.show.turn += 1;
    let turn = s.show.turn;
    let secs = ui.global::<S>().get_seconds().clamp(1, 60) as u64;
    slint::Timer::single_shot(Duration::from_secs(secs), move || {
        with(|s, ui| {
            if s.show.turn == turn && ui.global::<S>().get_running() {
                step(s, ui, 1);
            }
        });
    });
}

/// A video of the slideshow came to its end (or couldn't be played).
pub(super) fn video_ended() {
    with(|s, ui| {
        let g = ui.global::<S>();
        if g.get_on() && std::mem::take(&mut s.show.plays) {
            if !g.get_running() {
                // (stepped to while it waits: it goes on waiting, at this one)
            } else if s.show.ids.len() > 1 {
                step(s, ui, 1);
            } else {
                s.show.round = true;
                show_now(s, ui);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_that_ends_while_it_waits_stays_where_it_is() {
        let ui = pretend::window(false);
        let g = ui.global::<S>();
        g.set_on(true);
        g.set_running(false);
        with(|s, _| {
            s.show.ids = vec![1, 2];
            s.show.plays = true;
        });
        video_ended();
        let now = with(|s, _| (s.show.at, s.show.turn, s.show.plays));
        assert_eq!(now, Some((0, 0, false)));
    }
}
