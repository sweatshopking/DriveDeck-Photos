// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! For tests: the real window, on no screen, with keys and clicks of the test's own.

use super::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Mutex;

type Job = Box<dyn FnOnce() + Send>;

/// What threads want done on the window's.
static JOBS: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

struct Pretend(Rc<MinimalSoftwareWindow>, bool);

impl Platform for Pretend {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        self.1.then(|| Box::new(Proxy) as Box<dyn EventLoopProxy>)
    }
}

struct Proxy;

impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }

    fn invoke_from_event_loop(&self, job: Job) -> Result<(), slint::EventLoopError> {
        JOBS.lock().unwrap().push_back(job);
        Ok(())
    }
}

/// The window, 1600 by 1000, with nothing in it. `threads`: does what they ask for too, which only one
/// test of a process can have.
pub(super) fn window(threads: bool) -> PhotosWindow {
    let on = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    on.set_size(slint::PhysicalSize::new(1600, 1000));
    slint::platform::set_platform(Box::new(Pretend(on, threads))).unwrap();
    let ui = PhotosWindow::new().unwrap();
    WINDOW.set(Some(ui.as_weak()));
    STATE.set(Some(State::new(None, Default::default())));
    ui.show().unwrap();
    ui
}

/// Does what's waiting to be done.
pub(super) fn turn() {
    slint::platform::update_timers_and_animations();
    loop {
        // (one of them may want another)
        let job = JOBS.lock().unwrap().pop_front();
        let Some(job) = job else { break };
        job();
    }
}

pub(super) fn right_click(ui: &PhotosWindow, x: f32, y: f32) {
    press(ui, x, y, PointerEventButton::Right);
}

fn press(ui: &PhotosWindow, x: f32, y: f32, button: PointerEventButton) {
    let position = slint::LogicalPosition::new(x, y);
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    turn();
}

pub(super) fn key(ui: &PhotosWindow, key: slint::platform::Key) {
    let text: slint::SharedString = key.into();
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    turn();
}

/// Pressed at the first place, taken along to the others, and let go at the last.
pub(super) fn drag(ui: &PhotosWindow, places: &[(f32, f32)]) {
    let button = PointerEventButton::Left;
    let send = |e| ui.window().dispatch_event(e);
    let mut position = slint::LogicalPosition::default();
    for (n, (x, y)) in places.iter().enumerate() {
        position = slint::LogicalPosition::new(*x, *y);
        send(WindowEvent::PointerMoved { position });
        if n == 0 {
            send(WindowEvent::PointerPressed { position, button });
        }
    }
    send(WindowEvent::PointerReleased { position, button });
    turn();
}

/// The bar beside the people, the albums, the folders and the Recycle bin.
#[test]
fn the_bar_scrolls_what_is_stacked_up() {
    let ui = window(false);
    let some = |n| ModelRc::new(VecModel::from(vec![Folder::default(); n]));
    ui.global::<P>().set_on(true);
    // (the window is 1600 by 1000, and its heading 104 tall)
    for view in [1, 2, 3, 4] {
        let what = format!("view {view}");
        ui.set_view(view);
        ui.set_folders(some(90));
        ui.set_stacks_y(0.0);
        turn();
        // the foot of the bar: the end
        drag(&ui, &[(1591.0, 985.0)]);
        let end = ui.get_stacks_y();
        assert!(end < -1000.0, "{what}: {end}");
        // its handle is there now: taken half way up, and all the way
        drag(&ui, &[(1591.0, 985.0), (1591.0, 700.0)]);
        let half = ui.get_stacks_y();
        assert!(half > end + 100.0 && half < -100.0, "{what}: {half}");
        drag(&ui, &[(1591.0, 700.0), (1591.0, 300.0), (1591.0, -50.0)]);
        assert_eq!(ui.get_stacks_y(), 0.0, "{what}");
        // everything fits: nothing to scroll
        ui.set_folders(some(3));
        turn();
        drag(&ui, &[(1591.0, 985.0)]);
        assert_eq!(ui.get_stacks_y(), 0.0, "{what}");
    }
}

/// Up and Down scroll whatever page is there.
#[test]
fn up_and_down_scroll() {
    use slint::platform::Key;
    use std::cell::Cell;
    let ui = window(false);
    // (it glides: a moment, and it's there)
    let press = |k| {
        key(&ui, k);
        for _ in 0..12 {
            std::thread::sleep(std::time::Duration::from_millis(25));
            turn();
        }
    };
    ui.global::<P>().set_on(true);
    ui.set_folders(ModelRc::new(VecModel::from(vec![Folder::default(); 90])));
    ui.set_content_height(9000.0);
    // (months, people, folders, the Recycle bin; and every photo by itself)
    for (view, scale) in [(0, 1), (3, 0), (2, 0), (4, 0), (0, 0)] {
        let what = format!("view {view}, scale {scale}");
        ui.set_view(view);
        ui.set_scale(scale);
        turn();
        let at = || match (view, scale) {
            (0, 0) => ui.get_scroll_y(),
            _ => ui.get_stacks_y(),
        };
        press(Key::UpArrow);
        assert_eq!(at(), 0.0, "{what}: it's at the top");
        press(Key::DownArrow);
        let once = at();
        assert!(once < -50.0, "{what}: {once}");
        press(Key::DownArrow);
        assert!(at() < once - 50.0, "{what}: further");
        press(Key::UpArrow);
        press(Key::UpArrow);
        assert!(at().abs() < 1.0, "{what}: back at the top, not {}", at());
    }
    // the duplicates, over the page that was there
    let top = Rc::new(Cell::new(0.0));
    let c = ui.global::<C>();
    c.on_seen({
        let top = top.clone();
        move |y, _, _| top.set(y)
    });
    c.set_tall(9000.0);
    c.set_on(true);
    turn();
    press(Key::DownArrow);
    assert!(top.get() > 50.0, "the duplicates: {}", top.get());
    assert!(ui.get_scroll_y().abs() < 1.0, "what's under them stays");
    press(Key::UpArrow);
    assert!(top.get().abs() < 1.0);
}

#[test]
fn the_private_place_closes_what_asks_about_its_photos() {
    let ui = window(false);
    ui.global::<R>().set_open(true);
    ui.global::<W>().set_open(true);
    turn();
    ui.invoke_put_away();
    assert!(!ui.global::<R>().get_open() && !ui.global::<W>().get_open());
}

#[test]
fn the_arrow_keys_pass_by_what_a_menu_does_not_have() {
    use slint::platform::Key;
    use std::cell::RefCell;
    let ui = window(false);
    // a file that isn't in the library: most of the menu isn't there
    ui.set_viewing(true);
    ui.set_v_loose(true);
    let done = Rc::new(RefCell::new(Vec::new()));
    let note = |what: &'static str| {
        let done = done.clone();
        move |_| done.borrow_mut().push(what)
    };
    ui.on_copy_photo(note("copy"));
    ui.on_copy_file(note("copy the file"));
    ui.global::<R>().on_ask(note("print"));
    ui.on_item_in_files(note("where it is"));
    ui.on_ask_share(note("share"));
    ui.on_ask_delete(note("delete"));
    ui.on_heart(note("heart"));
    turn();
    for (arrow, times) in [
        (Key::DownArrow, 2),
        (Key::DownArrow, 3),
        (Key::DownArrow, 4),
        (Key::DownArrow, 5),
        (Key::UpArrow, 1),
        (Key::UpArrow, 3),
    ] {
        right_click(&ui, 600.0, 500.0);
        for _ in 0..times {
            key(&ui, arrow);
        }
        key(&ui, Key::Return);
    }
    assert_eq!(
        *done.borrow(),
        [
            "copy",
            "copy the file",
            "print",
            "where it is",
            "where it is",
            "copy the file"
        ]
    );
}

/// (Two things with one number: a click on the second does the first.)
#[test]
fn each_thing_in_a_menu_has_a_number_of_its_own() {
    let ui = std::str::from_utf8(include_bytes!("../../ui/app.slint")).unwrap();
    let twice = |text: &str, before: &str| {
        let mut all: Vec<u32> = (text.split(before).skip(1))
            .filter_map(|t| {
                let end = t.find(|c: char| !c.is_ascii_digit());
                t[..end.unwrap_or(t.len())].parse().ok()
            })
            .collect();
        all.sort();
        let twice: Vec<_> = (all.windows(2)).filter(|w| w[0] == w[1]).collect();
        assert!(!all.is_empty() && twice.is_empty(), "{twice:?}");
    };
    let menus: Vec<_> = ui.split("rows: [").skip(1).collect();
    assert!(menus.len() > 5);
    for m in menus {
        twice(m.split_once("];").unwrap().0, "id: ");
    }
    let does = ui.split_once("function photo-does(").unwrap().1;
    twice(does.split_once("\n    }").unwrap().0, "what == ");
}

#[test]
fn a_click_points_out_the_one_that_was_missed() {
    use slint::platform::Key;
    use std::cell::Cell;
    let ui = window(false);
    ui.set_viewing(true);
    ui.set_photo(Image::from_rgba8(slint::SharedPixelBuffer::new(150, 100)));
    let p = ui.global::<P>();
    let told = Rc::new(Cell::new(None));
    let t = told.clone();
    p.on_pointed(move |x, y| t.set(Some((x, y))));
    turn();
    let (x, y) = (ui.get_photo_x(), ui.get_photo_y());
    let (w, h) = (ui.get_photo_w(), ui.get_photo_h());
    assert!(w > 300.0 && h > 200.0, "the photo is there: {w} by {h}");
    let click = |a: f32, b: f32| press(&ui, x + w * a, y + h * b, PointerEventButton::Left);

    // nobody is being pointed out: a click is only a click
    click(0.3, 0.6);
    assert_eq!(told.take(), None);
    // (also right at the photo's side, where the one before it is a click away)
    for (a, b) in [(0.3, 0.6), (0.01, 0.5), (0.99, 0.5)] {
        p.set_pointing(1);
        turn();
        click(a, b);
        let (c, d) = told.take().unwrap();
        assert!(
            (a - c).abs() < 0.01 && (b - d).abs() < 0.01,
            "{a} {b}: {c} {d}"
        );
    }
    // Esc: not after all, and the photo stays open
    let back = Rc::new(Cell::new(false));
    let b = back.clone();
    ui.on_back(move || b.set(true));
    key(&ui, Key::Escape);
    assert_eq!((p.get_pointing(), back.get()), (0, false));
    click(0.3, 0.6);
    assert_eq!(told.take(), None);
}
