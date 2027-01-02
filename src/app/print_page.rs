// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! "Print": how the photos go on the pages, and then the desktop's own print window.

use super::*;
use crate::engine::file_types::is_supported_video;
use crate::print::{self, Asked, Look, Made};
use drivedeck_core::tr;
use std::time::Duration;

/// How many on each page.
const EACH: [usize; 4] = [1, 2, 4, 9];

static STOP: AtomicU64 = AtomicU64::new(0);

/// One after the other, so that one can be stopped.
static MAKING: Mutex<()> = Mutex::new(());

/// How far the pages are, until it's dropped (also when it goes wrong).
struct Far;

impl Far {
    fn say(&self, far: f32) {
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| ui.global::<R>().set_done(far));
        });
    }
}

impl Drop for Far {
    fn drop(&mut self) {
        self.say(-1.0);
    }
}

pub(super) fn connect(ui: &PhotosWindow) {
    std::thread::spawn(|| print::clear(print::READ));
    let r = ui.global::<R>();
    r.on_ask(|id| {
        with(|s, ui| {
            let files = photos(s, ui, i64::from(id));
            if files.is_empty() {
                ui.set_note(tr!("Videos can't be printed").into());
                ui.set_note_undo(false);
                return;
            }
            let r = ui.global::<R>();
            r.set_title(
                match files.len() {
                    1 => tr!("Print"),
                    n => tr!("Print {}", words::photos(n)),
                }
                .into(),
            );
            s.to_print = files;
            r.set_open(true);
        });
    });
    r.on_print(|| {
        with(go);
    });
    r.on_stop(|| {
        STOP.fetch_add(1, Ordering::AcqRel);
    });
}

/// The files of these photos, without the videos among them.
fn photos(s: &State, ui: &PhotosWindow, id: i64) -> Vec<PathBuf> {
    if let Some(l) = &s.loose {
        return vec![l.file.clone()]
            .into_iter()
            .filter(|f| !is_supported_video(f))
            .collect();
    }
    let ids = about(s, ui, id);
    super::those(&s.all, &ids)
        .into_iter()
        .filter(|i| !i.video)
        .filter_map(|i| Some(s.roots.get(&i.account)?.join(&i.path)))
        .collect()
}

/// What came of it, to be said.
enum End {
    Printed(Made),
    /// The pages are open in another app.
    Opened(Made),
    Not,
}

fn go(s: &mut State, ui: &PhotosWindow) {
    let r = ui.global::<R>();
    let look = Look {
        each: EACH[r.get_each().clamp(0, 3) as usize],
        fill: r.get_fill(),
    };
    let files = std::mem::take(&mut s.to_print);
    ui.invoke_print_done();
    std::thread::spawn(move || {
        let end = carefully(|| print(&files, &look)).and_then(|e| e);
        let text = match end {
            Ok(End::Not) => String::new(),
            Ok(End::Printed(m)) => said(
                match m.photos {
                    0 => tr!("Nothing was printed"),
                    n => tr!("{} sent to print", words::photos(n)),
                },
                m.problem,
            ),
            Ok(End::Opened(m)) => said(
                match m.photos {
                    0 => tr!("Nothing was printed"),
                    _ => tr!("The pages are open in your PDF viewer: print them there"),
                },
                m.problem,
            ),
            Err(e) => tr!("That didn't work: {}", e),
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|_, ui| {
                if !text.is_empty() {
                    ui.set_note(text.into());
                    ui.set_note_undo(false);
                }
            });
        });
    });
}

fn said(text: String, problem: Option<String>) -> String {
    match problem {
        Some(p) => format!("{text}. {p}"),
        None => text,
    }
}

fn print(files: &[PathBuf], look: &Look) -> Result<End, String> {
    let title = tr!("Print");
    let (chosen, paper) = match print::ask(&title)? {
        Asked::No => return Ok(End::Not),
        Asked::Print(c) => {
            let paper = c.paper;
            (Some(c), paper)
        }
        Asked::NoWindow => (None, print::Paper::usual()),
    };
    // (from here it isn't waiting for anybody any more: closing the window waits for it)
    let _working = Working::new();
    let _one = MAKING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let run = STOP.load(Ordering::Acquire);
    let on = || STOP.load(Ordering::Acquire) == run;
    let sheets = files.chunks(look.each).enumerate();
    let files: Vec<&PathBuf> = sheets
        .filter(|(n, _)| chosen.as_ref().is_none_or(|c| c.wants(*n)))
        .flat_map(|(_, f)| f)
        .collect();
    let mut left = files.iter().enumerate();
    let file = print::file().map_err(|e| changes::why(&e))?;
    let bar = Far;
    let out = std::io::BufWriter::new(file);
    let made = print::pages(out, &paper, look, || {
        let (n, f) = left.next().filter(|_| on())?;
        bar.say(n as f32 / files.len() as f32);
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        let img = crate::online::here(f)
            .and_then(|f| thumbs::decode(&f).ok_or_else(|| thumbs::why_not(&f)));
        Some(img.map_err(|e| format!("{name}: {e}")))
    });
    let (out, made) = made.map_err(|e| changes::why(&e))?;
    drop(bar);
    if !on() {
        return Ok(End::Not);
    }
    if made.photos == 0 {
        return Ok(End::Printed(made));
    }
    let mut file = out.into_inner().map_err(|e| changes::why(e.error()))?;
    std::io::Seek::rewind(&mut file).map_err(|e| changes::why(&e))?;
    let Some(chosen) = chosen else {
        print::open(&mut file)?;
        return Ok(End::Opened(made));
    };
    // (should the desktop's side of it die, there's never an answer)
    let (say, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || say.send(print::send(&title, &file, &chosen)));
    match told.recv_timeout(Duration::from_secs(600)) {
        Ok(Ok(true)) => Ok(End::Printed(made)),
        // (before Plasma 6.4 that's also what it says when it couldn't)
        Ok(Ok(false)) => Ok(End::Printed(Made::default())),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(tr!("the desktop couldn't print it")),
    }
}
