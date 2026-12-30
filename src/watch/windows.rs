// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Notices photos that come, change or go in the shown folders while the window is open. (Windows says
//! so, for a folder and all that's in it: nothing is looked through.)

use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::engine::file_types::{is_supported_picture, is_supported_video};
use crate::storage::key;
use crate::storage::sources::Source;

/// Quiet for this long before anything is looked at: files come in lots.
const QUIET: Duration = Duration::from_secs(3);
/// Though not longer than this, when they keep coming.
const LONGEST: Duration = Duration::from_secs(60);
/// How often it's looked whether a folder that isn't there (its drive isn't) has come.
const AGAIN: Duration = Duration::from_secs(10);

enum Told {
    By(notify::Result<Event>),
    Stop,
}

/// The running one ends when this is dropped.
struct Running(Sender<Told>);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.send(Told::Stop);
    }
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// Watches these folders from now on, and no others. `changed` is asked to look at them again; it
/// says false when it can't just now, and is asked again a little later.
pub fn start(sources: &[Source], changed: impl Fn() -> bool + Send + 'static) {
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    *running = None;
    if sources.is_empty() {
        return;
    }
    let sources = sources.to_vec();
    let (say, told) = channel();
    *running = Some(Running(say.clone()));
    std::thread::spawn(move || {
        if let Some(mut w) = Watch::new(sources, say) {
            w.run(&told, [QUIET, LONGEST, AGAIN], &changed);
        }
    });
}

struct Watch {
    watcher: RecommendedWatcher,
    sources: Vec<Source>,
    /// The sources that aren't there just now: nothing is told of those.
    away: Vec<usize>,
}

/// Nothing there, or only the empty folder a drive will be in.
fn is_away(root: &Path) -> bool {
    std::fs::read_dir(root).map_or(true, |mut d| d.next().is_none())
}

impl Watch {
    fn new(sources: Vec<Source>, say: Sender<Told>) -> Option<Self> {
        let watcher = notify::recommended_watcher(move |e| {
            let _ = say.send(Told::By(e));
        });
        let mut w = Self {
            watcher: watcher.ok()?,
            sources,
            away: Vec::new(),
        };
        for n in 0..w.sources.len() {
            if is_away(&w.sources[n].root) || !w.add(n) {
                w.away.push(n);
            }
        }
        Some(w)
    }

    fn add(&mut self, n: usize) -> bool {
        let root = &self.sources[n].root;
        let _ = self.watcher.unwatch(root);
        self.watcher.watch(root, RecursiveMode::Recursive).is_ok()
    }

    /// Watches those that have come since. Has one?
    fn came(&mut self) -> bool {
        let mut here = false;
        for n in std::mem::take(&mut self.away) {
            if !is_away(&self.sources[n].root) && self.add(n) {
                here = true;
            } else {
                self.away.push(n);
            }
        }
        here
    }

    /// A drive was taken out, or a folder deleted: from now on it's looked whether it comes again.
    fn left(&mut self) {
        for n in 0..self.sources.len() {
            let root = &self.sources[n].root;
            if !self.away.contains(&n) && !root.is_dir() {
                let _ = self.watcher.unwatch(root);
                self.away.push(n);
            }
        }
    }

    fn run(
        &mut self,
        told: &Receiver<Told>,
        [quiet, longest, again]: [Duration; 3],
        changed: &dyn Fn() -> bool,
    ) {
        // since when something waits to be looked at, and when the last of it came
        let mut waits: Option<(Instant, Instant)> = None;
        loop {
            let left = waits.map(|(first, last)| {
                let until = (last + quiet).min(first + longest);
                until.saturating_duration_since(Instant::now())
            });
            let left = match self.away.is_empty() {
                true => left,
                false => Some(left.map_or(again, |l| l.min(again))),
            };
            let event = match left {
                Some(l) => told.recv_timeout(l),
                None => told.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let ours = match event {
                Ok(Told::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(Told::By(e)) => self.ours(e),
                Err(RecvTimeoutError::Timeout) => false,
            };
            if self.came() || ours {
                let now = Instant::now();
                waits = Some((waits.map_or(now, |w| w.0), now));
            }
            if let Some((first, last)) = waits
                && (last.elapsed() >= quiet || first.elapsed() >= longest)
            {
                let now = Instant::now();
                waits = if changed() { None } else { Some((now, now)) };
            }
        }
    }

    /// Whether what happened is something for the library.
    fn ours(&mut self, e: notify::Result<Event>) -> bool {
        let Ok(e) = e else {
            self.left();
            return true;
        };
        if e.need_rescan() {
            // (more than it could say)
            return true;
        }
        if e.paths.iter().any(|p| self.is_root(p)) && matches!(e.kind, EventKind::Remove(_)) {
            self.left();
            return true;
        }
        e.paths.iter().any(|p| self.is_shown(p, &e.kind))
    }

    fn is_root(&self, p: &Path) -> bool {
        self.sources.iter().any(|s| s.root == p)
    }

    fn is_shown(&self, p: &Path, kind: &EventKind) -> bool {
        let rel = self
            .sources
            .iter()
            .filter_map(|s| Some((s, key(p.strip_prefix(&s.root).ok()?))))
            // (hidden ones, and those that are left out)
            .find(|(s, k)| {
                let hidden = k.split('/').any(|n| n.starts_with('.'));
                !k.is_empty() && !hidden && !s.skips(k) && !s.skips(&format!("{k}/"))
            });
        if rel.is_none() {
            return false;
        }
        let photo = is_supported_picture(p) || is_supported_video(p);
        match kind {
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => true,
            // (a folder with another name: the old one is gone, so it can't be asked)
            EventKind::Modify(ModifyKind::Name(RenameMode::To)) => photo || p.is_dir(),
            EventKind::Modify(ModifyKind::Name(_)) => photo || p.extension().is_none(),
            // (a folder "changes" whenever something in it does: that's told by itself)
            _ => photo,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running one with short waits, and what it says.
    fn watch(
        sources: Vec<Source>,
        busy_once: bool,
    ) -> (Receiver<()>, Sender<Told>, std::thread::JoinHandle<()>) {
        let (say, heard) = channel();
        let (to, told) = channel();
        let mut w = Watch::new(sources, to.clone()).unwrap();
        let ms = Duration::from_millis;
        let t = std::thread::spawn(move || {
            // (busy the first time: asked again)
            let busy = std::cell::Cell::new(busy_once);
            w.run(&told, [ms(150), ms(1500), ms(50)], &|| {
                say.send(()).unwrap();
                !busy.replace(false)
            });
        });
        (heard, to, t)
    }

    fn soon(r: &Receiver<()>) -> bool {
        r.recv_timeout(Duration::from_secs(4)).is_ok()
    }

    fn never(r: &Receiver<()>) -> bool {
        r.recv_timeout(Duration::from_millis(600)).is_err()
    }

    fn added(root: &Path) -> Source {
        Source::added(&root.to_string_lossy())
    }

    #[test]
    fn says_when_photos_come_and_go() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Zoë 日本");
        std::fs::create_dir_all(root.join("Trips/Out")).unwrap();
        let mut s = added(&root);
        s.skip = vec!["Trips/Out/".into()];
        let (r, stop, t) = watch(vec![s], true);
        std::fs::write(root.join("Trips/a.jpg"), "a").unwrap();
        assert!(
            soon(&r) && soon(&r) && never(&r),
            "a new one, and asked again"
        );
        std::fs::write(root.join("Trips/a.txt"), "a").unwrap();
        std::fs::write(root.join("Trips/.b.jpg"), "a").unwrap();
        std::fs::write(root.join("Trips/Out/c.jpg"), "a").unwrap();
        assert!(never(&r), "nothing Photos shows");
        std::fs::create_dir(root.join("New")).unwrap();
        assert!(soon(&r) && never(&r), "a new folder");
        std::fs::write(root.join("New/d.mp4"), "a").unwrap();
        assert!(soon(&r) && never(&r), "a video in it");
        std::fs::rename(root.join("New/d.mp4"), root.join("e.mp4")).unwrap();
        assert!(soon(&r) && never(&r), "moved");
        std::fs::rename(root.join("New"), root.join("Newer")).unwrap();
        assert!(soon(&r) && never(&r), "a folder with another name");
        std::fs::remove_file(root.join("e.mp4")).unwrap();
        assert!(soon(&r) && never(&r), "gone");
        stop.send(Told::Stop).unwrap();
        t.join().unwrap();
    }

    #[test]
    fn a_drive_that_comes_later_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        // one that isn't there at all, and the empty folder that another drive will be in
        let roots = [dir.path().join("Stick/Photos"), dir.path().join("Disk")];
        std::fs::create_dir(&roots[1]).unwrap();
        let (r, stop, t) = watch(roots.iter().map(|r| added(r)).collect(), false);
        assert!(never(&r), "nothing has come");
        for root in roots {
            std::fs::create_dir_all(root.join("Trips")).unwrap();
            assert!(soon(&r) && never(&r), "it's there, and that's said once");
            std::fs::write(root.join("Trips/a.jpg"), "a").unwrap();
            assert!(soon(&r) && never(&r), "and it's watched");
            std::fs::remove_dir_all(&root).unwrap();
            while !never(&r) {}
            std::fs::create_dir_all(root.join("Trips")).unwrap();
            assert!(soon(&r), "out, and in again");
            while !never(&r) {}
        }
        stop.send(Told::Stop).unwrap();
        t.join().unwrap();
    }
}
