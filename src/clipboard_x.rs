// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Copying on desktops that still speak X11: a window that's never seen owns what was copied, and
//! hands it over whenever something is pasted, big pictures a piece at a time.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux, EventMask, PropMode,
    Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::clipboard::Content;

x11rb::atom_manager! {
    Names: NamesCookie {
        CLIPBOARD, TARGETS, TIMESTAMP, INCR,
        _DDP_COPY,
    }
}

/// Whoever pastes and has gone quiet isn't waited for longer than this.
const QUIET: Duration = Duration::from_secs(20);

/// Who is being given something in pieces, and in which of its properties.
type Asked = HashMap<(u32, Atom), Sender<()>>;

struct Shared {
    x: RustConnection,
    names: Names,
    window: u32,
    /// What was copied, and when (in the desktop's time; 0 until it said).
    what: Mutex<Option<(Content, u32)>>,
    asked: Mutex<Asked>,
}

pub struct Copier(Arc<Shared>);

impl Copier {
    pub fn new() -> Option<Self> {
        let (x, screen) = x11rb::connect(None).ok()?;
        let shared = Arc::new(Shared::new(x, screen).ok()?);
        let s = shared.clone();
        std::thread::spawn(move || {
            while let Ok(e) = s.x.wait_for_event() {
                if s.event(e).is_err() {
                    break;
                }
            }
        });
        Some(Copier(shared))
    }

    pub fn copy(&self, what: Content) {
        let s = &self.0;
        *s.what.lock().unwrap_or_else(|e| e.into_inner()) = Some((what, 0));
        // (the desktop's time comes back with this change: it's what makes the copy the newest)
        let none: [u8; 0] = [];
        let _ = s.x.change_property8(
            PropMode::APPEND,
            s.window,
            s.names._DDP_COPY,
            AtomEnum::STRING,
            &none,
        );
        let _ = s.x.flush();
    }
}

impl Drop for Copier {
    fn drop(&mut self) {
        // (its own window going away ends the thread)
        let _ = self.0.x.destroy_window(self.0.window);
        let _ = self.0.x.flush();
    }
}

impl Shared {
    fn new(x: RustConnection, screen: usize) -> Result<Self, ReplyOrIdError> {
        let names = Names::new(&x)?.reply()?;
        let window = x.generate_id()?;
        let root = x.setup().roots[screen].root;
        x.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
        Ok(Shared {
            x,
            names,
            window,
            what: Mutex::new(None),
            asked: Mutex::default(),
        })
    }

    /// An error ends it: the desktop is gone.
    fn event(self: &Arc<Self>, e: Event) -> Result<(), ReplyOrIdError> {
        match e {
            Event::PropertyNotify(e) if e.window == self.window => {
                let mut what = self.what.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((_, time @ 0)) = &mut *what {
                    *time = e.time;
                    let clipboard = self.names.CLIPBOARD;
                    self.x.set_selection_owner(self.window, clipboard, e.time)?;
                    self.x.flush()?;
                }
            }
            // (a piece was taken: the next one)
            Event::PropertyNotify(e) if e.state == Property::DELETE => {
                let asked = self.asked.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(next) = asked.get(&(e.window, e.atom)) {
                    let _ = next.send(());
                }
            }
            // (something else was copied since)
            Event::SelectionClear(e) if e.owner == self.window => {
                let mut what = self.what.lock().unwrap_or_else(|e| e.into_inner());
                // (unless it's told about the one before this copy)
                if what.as_ref().is_some_and(|w| w.1 != 0 && w.1 <= e.time) {
                    *what = None;
                }
            }
            Event::SelectionRequest(e) => {
                let s = self.clone();
                // (a picture may still be being made ready, and pasting may be slow)
                std::thread::spawn(move || s.answer(&e));
            }
            Event::DestroyNotify(e) if e.window == self.window => {
                return Err(x11rb::errors::ConnectionError::UnknownError.into());
            }
            _ => {}
        }
        Ok(())
    }

    fn answer(&self, e: &SelectionRequestEvent) {
        // (old programs name no property)
        let property = if e.property == u32::from(AtomEnum::NONE) {
            e.target
        } else {
            e.property
        };
        let given = self.give(e, property).unwrap_or(false);
        // (`give` says it itself for pieces)
        if !given {
            let _ = self.tell(e, AtomEnum::NONE.into());
        }
    }

    /// Says that it's there (or, with no property, that there's nothing).
    fn tell(&self, e: &SelectionRequestEvent, property: Atom) -> Result<(), ReplyOrIdError> {
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property,
        };
        self.x
            .send_event(false, e.requestor, EventMask::NO_EVENT, event)?;
        self.x.flush()?;
        Ok(())
    }

    fn give(&self, e: &SelectionRequestEvent, property: Atom) -> Result<bool, ReplyOrIdError> {
        let now = self.what.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some((what, time)) = now else {
            return Ok(false);
        };
        let n = &self.names;
        let put = |kind: Atom, numbers: &[u32]| -> Result<bool, ReplyOrIdError> {
            self.x
                .change_property32(PropMode::REPLACE, e.requestor, property, kind, numbers)?
                .check()?;
            self.tell(e, property)?;
            Ok(true)
        };
        if e.target == n.TIMESTAMP {
            return put(AtomEnum::INTEGER.into(), &[time]);
        }
        let mut kinds = Vec::new();
        for k in what.kinds() {
            let atom = self.x.intern_atom(false, k.as_bytes())?.reply()?.atom;
            kinds.push((atom, *k));
        }
        if e.target == n.TARGETS {
            let mut all = vec![n.TARGETS, n.TIMESTAMP];
            all.extend(kinds.iter().map(|k| k.0));
            return put(AtomEnum::ATOM.into(), &all);
        }
        let Some(data) = kinds
            .iter()
            .find(|k| k.0 == e.target)
            .and_then(|k| what.give(k.1))
        else {
            return Ok(false);
        };
        let most = (self.x.maximum_request_bytes() / 2).clamp(1 << 10, 1 << 18);
        if data.len() <= most {
            self.x
                .change_property8(PropMode::REPLACE, e.requestor, property, e.target, &data)?
                .check()?;
            self.tell(e, property)?;
            return Ok(true);
        }
        // In pieces: each is put there once the one before was taken, and an empty one ends it.
        let (send, taken) = channel();
        let key = (e.requestor, property);
        let asked = || self.asked.lock().unwrap_or_else(|e| e.into_inner());
        asked().insert(key, send);
        let done = self.pieces(e, property, &data, most, &taken);
        asked().remove(&key);
        // (it may have gone; either way it was answered)
        done.map(|()| true).or(Ok(true))
    }

    fn pieces(
        &self,
        e: &SelectionRequestEvent,
        property: Atom,
        data: &[u8],
        most: usize,
        taken: &Receiver<()>,
    ) -> Result<(), ReplyOrIdError> {
        let watch = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        self.x
            .change_window_attributes(e.requestor, &watch)?
            .check()?;
        let size = [u32::try_from(data.len()).unwrap_or(u32::MAX)];
        self.x
            .change_property32(
                PropMode::REPLACE,
                e.requestor,
                property,
                self.names.INCR,
                &size,
            )?
            .check()?;
        self.tell(e, property)?;
        for piece in data.chunks(most).chain([&[][..]]) {
            if taken.recv_timeout(QUIET).is_err() {
                break;
            }
            self.x
                .change_property8(PropMode::REPLACE, e.requestor, property, e.target, piece)?
                .check()?;
        }
        let leave = ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT);
        self.x.change_window_attributes(e.requestor, &leave)?;
        self.x.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::Later;

    fn xclip(kind: &str) -> Option<Vec<u8>> {
        let out = std::process::Command::new("timeout")
            .args(["10", "xclip", "-selection", "clipboard", "-o", "-t", kind])
            .output()
            .unwrap();
        out.status.success().then_some(out.stdout)
    }

    /// Against a real X server and another program: `DISPLAY` has to be one of its own, never a
    /// desktop somebody uses (tools/x11-test.sh).
    #[test]
    #[ignore = "needs an X server of its own, and xclip"]
    fn another_program_pastes_it() {
        assert!(
            std::env::var_os("DDP_OWN_X").is_some(),
            "only by tools/x11-test.sh"
        );
        let c = Copier::new().unwrap();
        let wait = || std::thread::sleep(Duration::from_millis(200));
        c.copy(Content::Text("Zoë".into()));
        wait();
        assert_eq!(xclip("UTF8_STRING").unwrap(), "Zoë".as_bytes());
        assert!(xclip("image/png").is_none());

        c.copy(Content::Files(vec!["/a b.jpg".into()]));
        wait();
        assert_eq!(xclip("text/uri-list").unwrap(), b"file:///a%20b.jpg\r\n");
        let kinds = String::from_utf8(xclip("TARGETS").unwrap()).unwrap();
        assert!(kinds.contains("x-special/gnome-copied-files") && !kinds.contains("image/png"));

        // 30 MB, which goes in pieces, pasted before it's ready, by two at once
        let big: Vec<u8> = (0..30_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
        let later = Arc::new(Later::default());
        c.copy(Content::Picture(later.clone()));
        wait();
        std::thread::scope(|s| {
            let two = [0, 1].map(|_| s.spawn(|| xclip("image/png")));
            wait();
            later.set(Some(big.clone()));
            for t in two {
                assert!(t.join().unwrap().unwrap() == big);
            }
        });
        // exactly some pieces long, and nothing at all
        for n in [1 << 18, 1 << 19, 0] {
            let l = Arc::new(Later::default());
            l.set(Some(vec![5; n]));
            c.copy(Content::Picture(l));
            wait();
            assert_eq!(xclip("image/png").unwrap().len(), n);
        }

        // another program copies: that's what's pasted then, and ours is let go of
        let mut other = std::process::Command::new("xclip")
            .args(["-selection", "clipboard", "-i"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut other.stdin.take().unwrap(), b"theirs").unwrap();
        other.wait().unwrap();
        wait();
        assert_eq!(xclip("UTF8_STRING").unwrap(), b"theirs");
        assert!(c.0.what.lock().unwrap().is_none());
        // and back
        c.copy(Content::Text("ours".into()));
        wait();
        assert_eq!(
            xclip("STRING").or_else(|| xclip("UTF8_STRING")).unwrap(),
            b"ours"
        );
    }
}
