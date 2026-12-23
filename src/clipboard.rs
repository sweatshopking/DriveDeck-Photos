// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Copying photos and files (the window toolkit only copies text). It speaks plain Wayland, which
//! every such desktop has, on the window's own connection; and X11 where that's what the desktop
//! speaks (`clipboard_x`). What's copied is handed over when
//! something is pasted, and is gone when Photos closes, like any app's. The same connection hears
//! of files that are dropped on the window, and has the ones to paste.

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_data_device::{self, WlDataDevice},
    wl_data_device_manager::{DndAction, WlDataDeviceManager},
    wl_data_offer::{self, WlDataOffer},
    wl_data_source::{self, WlDataSource},
    wl_keyboard::{self, WlKeyboard},
    wl_pointer::{self, WlPointer},
    wl_registry,
    wl_seat::{self, WlSeat},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};

/// A picture that's still being made ready: a paste waits for it. None inside: it can't be read.
#[derive(Default)]
pub struct Later {
    done: Mutex<Option<Option<Arc<Vec<u8>>>>>,
    ready: Condvar,
}

impl Later {
    pub fn set(&self, data: Option<Vec<u8>>) {
        *self.done.lock().unwrap_or_else(|e| e.into_inner()) = Some(data.map(Arc::new));
        self.ready.notify_all();
    }

    fn get(&self) -> Option<Arc<Vec<u8>>> {
        let mut d = self.done.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(d) = &*d {
                return d.clone();
            }
            d = self.ready.wait(d).unwrap_or_else(|e| e.into_inner());
        }
    }
}

#[derive(Clone)]
pub enum Content {
    /// A picture, as PNG: every pixel, and nothing about where or when it was taken.
    Picture(Arc<Later>),
    Files(Vec<PathBuf>),
    Text(String),
}

const PNG: &str = "image/png";
/// Plain text: every name it goes by.
const TEXT: [&str; 3] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"];
const URIS: &str = "text/uri-list";
/// What GNOME's and Cinnamon's file managers look for.
const GNOME: &str = "x-special/gnome-copied-files";

impl Content {
    pub(crate) fn kinds(&self) -> &'static [&'static str] {
        match self {
            Content::Picture(_) => &[PNG],
            Content::Files(_) => &[URIS, GNOME],
            Content::Text(_) => &TEXT,
        }
    }

    /// It can wait for the picture: never on the window's thread.
    pub(crate) fn give(&self, kind: &str) -> Option<Arc<Vec<u8>>> {
        match self {
            Content::Picture(p) if kind == PNG => p.get(),
            Content::Text(t) if TEXT.contains(&kind) => Some(Arc::new(t.clone().into_bytes())),
            Content::Files(f) => {
                let uris: Vec<String> = f
                    .iter()
                    .filter_map(|p| url::Url::from_file_path(p).ok())
                    .map(String::from)
                    .collect();
                match kind {
                    URIS => Some(uris.iter().map(|u| format!("{u}\r\n")).collect::<String>()),
                    GNOME => Some(format!("copy\n{}", uris.join("\n"))),
                    _ => None,
                }
                .map(|t| Arc::new(t.into_bytes()))
            }
            _ => None,
        }
    }
}

/// What the desktop told: its devices, and the latest key press or click (a copy has to follow
/// one, so that no app can change the clipboard behind the user's back).
struct Seat {
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    serial: u32,
    /// Files that were copied elsewhere, and those held over the window. Only what can be files is
    /// kept, and it's read only when it's pasted or dropped.
    copied: Option<WlDataOffer>,
    held: Option<WlDataOffer>,
    files: (Sender<Vec<PathBuf>>, Receiver<Vec<PathBuf>>),
}

impl Default for Seat {
    fn default() -> Self {
        Seat {
            keyboard: None,
            pointer: None,
            serial: 0,
            copied: None,
            held: None,
            files: channel(),
        }
    }
}

/// The kinds of data an offer has.
type Kinds = Mutex<Vec<String>>;

fn has_files(offer: &WlDataOffer) -> bool {
    offer.data::<Kinds>().is_some_and(|k| {
        k.lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|k| k == URIS)
    })
}

/// "file:///a%20b.jpg", one on a line; what isn't on this computer isn't taken.
fn files_in(list: &str) -> Vec<PathBuf> {
    list.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| url::Url::parse(l).ok())
        .filter(|u| u.scheme() == "file")
        .filter_map(|u| u.to_file_path().ok())
        .collect()
}

/// Has the files of an offer read, without waiting for them here. `dropped`: it's done with after.
fn fetch(offer: WlDataOffer, dropped: bool, to: Sender<Vec<PathBuf>>, connection: &Connection) {
    let Ok((from, end)) = std::io::pipe() else {
        return;
    };
    offer.receive(URIS.into(), end.as_fd());
    let _ = connection.flush();
    drop(end);
    let connection = connection.clone();
    std::thread::spawn(move || {
        let mut list = Vec::new();
        let _ = from.take(16 << 20).read_to_end(&mut list);
        if dropped {
            if offer.version() >= 3 {
                offer.finish();
            }
            offer.destroy();
            let _ = connection.flush();
        }
        let _ = to.send(files_in(&String::from_utf8_lossy(&list)));
    });
}

pub enum Clipboard {
    Wayland(Box<Wayland>),
    X11(crate::clipboard_x::Copier),
}

impl Clipboard {
    /// None when there's no window yet.
    pub fn new(window: &slint::Window) -> Option<Self> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = window.window_handle();
        match handle.window_handle().ok()?.as_raw() {
            RawWindowHandle::Wayland(_) => Wayland::new(window).map(|w| Self::Wayland(Box::new(w))),
            RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_) => {
                crate::clipboard_x::Copier::new().map(Self::X11)
            }
            _ => None,
        }
    }

    /// Answers what the desktop asked since the last time (a paste, mostly).
    pub fn tend(&mut self) {
        if let Self::Wayland(w) = self {
            w.tend();
        }
    }

    /// Files are held over the window.
    pub fn over(&self) -> bool {
        matches!(self, Self::Wayland(w) if w.seat.held.is_some())
    }

    /// Files that were dropped, or that `paste` asked for.
    pub fn came(&mut self) -> Option<Vec<PathBuf>> {
        match self {
            Self::Wayland(w) => w.seat.files.1.try_recv().ok(),
            Self::X11(_) => None,
        }
    }

    /// Asks for the files that were copied, if it's files.
    pub fn paste(&mut self) {
        if let Self::Wayland(w) = self {
            w.tend();
            if let Some(o) = &w.seat.copied {
                fetch(o.clone(), false, w.seat.files.0.clone(), &w.connection);
            }
        }
    }

    pub fn copy(&mut self, what: Content) {
        match self {
            Self::Wayland(w) => w.copy(what),
            Self::X11(x) => x.copy(what),
        }
    }
}

pub struct Wayland {
    seat: Seat,
    queue: EventQueue<Seat>,
    connection: Connection,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
}

impl Wayland {
    fn new(window: &slint::Window) -> Option<Self> {
        let (connection, _) = crate::blur::surface_of(window)?;
        let (globals, mut queue) = registry_queue_init::<Seat>(&connection).ok()?;
        let qh = queue.handle();
        let wl_seat: WlSeat = globals.bind(&qh, 1..=5, ()).ok()?;
        let manager: WlDataDeviceManager = globals.bind(&qh, 1..=3, ()).ok()?;
        let device = manager.get_data_device(&wl_seat, &qh, ());
        let mut seat = Seat::default();
        queue.roundtrip(&mut seat).ok()?;
        Some(Wayland {
            seat,
            queue,
            connection,
            manager,
            device,
        })
    }

    fn tend(&mut self) {
        let _ = self.queue.dispatch_pending(&mut self.seat);
        let _ = self.connection.flush();
    }

    fn copy(&mut self, what: Content) {
        self.tend();
        let kinds = what.kinds();
        let source = self.manager.create_data_source(&self.queue.handle(), what);
        for k in kinds {
            source.offer((*k).into());
        }
        self.device.set_selection(Some(&source), self.seat.serial);
        let _ = self.connection.flush();
    }
}

impl Dispatch<WlDataSource, Content> for Seat {
    fn event(
        _: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        what: &Content,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => hand_over(what.clone(), mime_type, fd),
            // (something else was copied since)
            wl_data_source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

/// Big pictures and slow readers: on a thread of its own.
fn hand_over(what: Content, kind: String, to: OwnedFd) {
    std::thread::spawn(move || {
        if let Some(data) = what.give(&kind) {
            // (some programs hand over a pipe that doesn't wait: a big picture would be cut short)
            // SAFETY: an open descriptor of our own; only its flags are changed
            unsafe {
                use std::os::fd::AsRawFd;
                let flags = libc::fcntl(to.as_raw_fd(), libc::F_GETFL);
                if flags >= 0 {
                    libc::fcntl(to.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK);
                }
            }
            // (whoever pastes may stop reading halfway: nothing to do about it)
            let _ = std::fs::File::from(to).write_all(&data);
        }
    });
}

impl Dispatch<WlSeat, ()> for Seat {
    fn event(
        s: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = event
        {
            if !c.contains(wl_seat::Capability::Keyboard) {
                s.keyboard = None;
            } else if s.keyboard.is_none() {
                s.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if !c.contains(wl_seat::Capability::Pointer) {
                s.pointer = None;
            } else if s.pointer.is_none() {
                s.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Seat {
    fn event(
        s: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // (only the event's number is kept, never which key it was)
        if let wl_keyboard::Event::Key { serial, .. } | wl_keyboard::Event::Enter { serial, .. } =
            event
        {
            s.serial = serial;
        }
    }
}

impl Dispatch<WlPointer, ()> for Seat {
    fn event(
        s: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button { serial, .. } = event {
            s.serial = serial;
        }
    }
}

impl Dispatch<WlDataDevice, ()> for Seat {
    fn event(
        s: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        connection: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // (what others copied is offered to every window: what isn't files isn't wanted)
        let files = |o: Option<WlDataOffer>| {
            let o = o?;
            if has_files(&o) {
                return Some(o);
            }
            o.destroy();
            None
        };
        match event {
            wl_data_device::Event::Selection { id } => {
                if let Some(o) = std::mem::replace(&mut s.copied, files(id)) {
                    o.destroy();
                }
            }
            wl_data_device::Event::Enter { serial, id, .. } => {
                if let Some(o) = s.held.take() {
                    o.destroy();
                }
                s.held = files(id);
                if let Some(o) = &s.held {
                    o.accept(serial, Some(URIS.into()));
                    if o.version() >= 3 {
                        // (copied, never moved: nothing is taken away from where it was)
                        o.set_actions(DndAction::Copy, DndAction::Copy);
                    }
                }
            }
            wl_data_device::Event::Leave => {
                if let Some(o) = s.held.take() {
                    o.destroy();
                }
            }
            wl_data_device::Event::Drop => {
                if let Some(o) = s.held.take() {
                    fetch(o, true, s.files.0.clone(), connection);
                }
            }
            _ => {}
        }
    }

    event_created_child!(Seat, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Kinds::default()),
    ]);
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Seat {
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

impl Dispatch<WlDataOffer, Kinds> for Seat {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        kinds: &Kinds,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            kinds
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(mime_type);
        }
    }
}
delegate_noop!(Seat: ignore WlDataDeviceManager);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_given_the_way_file_managers_want_them() {
        let f = Content::Files(vec!["/a/Zoë 1.jpg".into(), "/b.jpg".into()]);
        let text = |k| f.give(k).map(|d| String::from_utf8(d.to_vec()).unwrap());
        assert_eq!(
            text(URIS).unwrap(),
            "file:///a/Zo%C3%AB%201.jpg\r\nfile:///b.jpg\r\n"
        );
        assert_eq!(
            text(GNOME).unwrap(),
            "copy\nfile:///a/Zo%C3%AB%201.jpg\nfile:///b.jpg"
        );
        assert!(text(PNG).is_none());
    }

    #[test]
    fn files_are_read_the_way_file_managers_give_them() {
        let list =
            "# made by\r\nfile:///a/Zo%C3%AB%201.jpg\r\nhttps://x.org/b.jpg\r\nfile:///c\r\n";
        assert_eq!(files_in(list), ["/a/Zoë 1.jpg", "/c"].map(PathBuf::from));
        assert!(files_in("").is_empty());
    }

    #[test]
    fn a_paste_waits_for_the_picture() {
        let p = Arc::new(Later::default());
        let c = Content::Picture(p.clone());
        let paste = std::thread::spawn(move || c.give(PNG));
        std::thread::sleep(std::time::Duration::from_millis(30));
        p.set(Some(vec![1, 2]));
        assert_eq!(*paste.join().unwrap().unwrap(), [1, 2]);
        let gone = Arc::new(Later::default());
        gone.set(None);
        assert!(Content::Picture(gone).give(PNG).is_none());
    }
}
