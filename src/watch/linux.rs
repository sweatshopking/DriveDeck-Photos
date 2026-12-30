// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Notices photos that come, change or go in the shown folders while the window is open (the
//! kernel says so: nothing is looked through, and a drive that sleeps isn't woken).

use std::collections::HashMap;
use std::io::{PipeWriter, Read};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::engine::file_types::{is_supported_picture, is_supported_video};
use crate::storage::sources::Source;

/// Quiet for this long before anything is looked at: files come in lots.
const QUIET: Duration = Duration::from_secs(3);
/// Though not longer than this, when they keep coming.
const LONGEST: Duration = Duration::from_secs(60);
/// How often it's looked whether a folder that isn't there (its drive isn't) has come.
const AGAIN: Duration = Duration::from_secs(10);

/// The running one ends when this is dropped.
static STOP: Mutex<Option<PipeWriter>> = Mutex::new(None);

/// Watches these folders from now on, and no others. `changed` is asked to look at them again; it
/// says false when it can't just now, and is asked again a little later.
pub fn start(sources: &[Source], changed: impl Fn() -> bool + Send + 'static) {
    let mut stop = STOP.lock().unwrap_or_else(|e| e.into_inner());
    *stop = None;
    if sources.is_empty() {
        return;
    }
    let Ok((ended, ends)) = std::io::pipe() else {
        return;
    };
    *stop = Some(ends);
    let sources = sources.to_vec();
    std::thread::spawn(move || {
        if let Some(mut w) = Watch::new(sources) {
            w.run(ended.as_raw_fd(), [QUIET, LONGEST, AGAIN], &changed);
        }
    });
}

struct Watch {
    file: std::fs::File,
    sources: Vec<Source>,
    /// Each watched folder: which source's, and where.
    folders: HashMap<i32, (usize, PathBuf)>,
    /// The sources that aren't there just now: nothing is told of those.
    away: Vec<usize>,
}

/// Nothing there, or only the empty folder a drive will be in.
fn is_away(root: &Path) -> bool {
    std::fs::read_dir(root).map_or(true, |mut d| d.next().is_none())
}

impl Watch {
    fn new(sources: Vec<Source>) -> Option<Self> {
        // SAFETY: no pointers; what comes back is checked and owned here alone.
        let fd = unsafe {
            let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))?
        };
        let mut w = Self {
            file: fd.into(),
            sources,
            folders: HashMap::new(),
            away: Vec::new(),
        };
        for n in 0..w.sources.len() {
            let root = w.sources[n].root.clone();
            if is_away(&root) {
                w.away.push(n);
            }
            w.add(n, &root);
        }
        Some(w)
    }

    /// A folder and those in it, but the hidden ones and those that are left out.
    fn add(&mut self, n: usize, folder: &Path) {
        let s = self.sources[n].clone();
        let folders = walkdir::WalkDir::new(folder)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                // (the folder itself may be a link to one on another drive)
                (e.file_type().is_dir() || e.path() == s.root)
                    && (e.path() == s.root || !e.file_name().as_bytes().starts_with(b"."))
                    && !e.path().strip_prefix(&s.root).is_ok_and(|r| {
                        !r.as_os_str().is_empty()
                            && crate::storage::sources::is_out(
                                &s.skip,
                                &format!("{}/", r.to_string_lossy()),
                            )
                    })
            })
            .filter_map(Result::ok);
        let what = libc::IN_CLOSE_WRITE
            | libc::IN_MOVED_TO
            | libc::IN_MOVED_FROM
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_ONLYDIR;
        for f in folders {
            let Ok(path) = std::ffi::CString::new(f.path().as_os_str().as_bytes()) else {
                continue;
            };
            // SAFETY: `path` ends with a zero and lives through the call.
            let id = unsafe { libc::inotify_add_watch(self.file.as_raw_fd(), path.as_ptr(), what) };
            if id >= 0 {
                self.folders.insert(id, (n, f.path().to_path_buf()));
            } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOSPC) {
                // (as many as the system allows: the rest is found the next time Photos starts)
                return;
            }
        }
    }

    /// Watches those that have come since. Has one?
    fn came(&mut self) -> bool {
        let sources = &self.sources;
        let here: Vec<usize> = (self.away)
            .extract_if(.., |n| !is_away(&sources[*n].root))
            .collect();
        for n in &here {
            let root = self.sources[*n].root.clone();
            self.add(*n, &root);
        }
        !here.is_empty()
    }

    fn run(
        &mut self,
        ended: i32,
        [quiet, longest, again]: [Duration; 3],
        changed: &dyn Fn() -> bool,
    ) {
        // since when something waits to be looked at, and when the last of it came
        let mut waits: Option<(Instant, Instant)> = None;
        loop {
            let left = waits.map(|(first, last)| {
                let now = Instant::now();
                let until = (last + quiet).min(first + longest);
                until.saturating_duration_since(now)
            });
            let left = match self.away.is_empty() {
                true => left,
                false => Some(left.map_or(again, |l| l.min(again))),
            };
            let mut on = [ended, self.file.as_raw_fd()].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            let most = left.map_or(-1, |d| d.as_millis() as i32 + 1);
            // SAFETY: two entries, both here, both open.
            let n = unsafe { libc::poll(on.as_mut_ptr(), 2, most) };
            if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return;
            }
            if n > 0 && on[0].revents != 0 {
                return;
            }
            let told = n > 0 && on[1].revents != 0 && self.told();
            if self.came() || told {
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

    /// Reads what happened. True when it's something for the library.
    fn told(&mut self) -> bool {
        const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
        let (mut ours, mut buf) = (false, [0u8; 16 * 1024]);
        while let Ok(n @ 1..) = self.file.read(&mut buf) {
            let mut at = 0;
            while at + HEAD <= n {
                let number = |k: usize| {
                    let b = &buf[at + 4 * k..at + 4 * k + 4];
                    u32::from_ne_bytes([b[0], b[1], b[2], b[3]])
                };
                // (which folder, what, a number that isn't needed, how long the name is)
                let (id, what, long) = (number(0) as i32, number(1), number(3) as usize);
                let name = &buf[at + HEAD..(at + HEAD + long).min(n)];
                let name = name.split(|b| *b == 0).next().unwrap_or_default();
                at += HEAD + long;
                if what & libc::IN_Q_OVERFLOW != 0 {
                    // (more than it could say: folders may have come too)
                    for k in 0..self.sources.len() {
                        let root = self.sources[k].root.clone();
                        self.add(k, &root);
                    }
                    ours = true;
                    continue;
                }
                if what & libc::IN_IGNORED != 0 {
                    // (its drive was taken out, or the folder deleted)
                    if let Some((k, folder)) = self.folders.remove(&id)
                        && folder == self.sources[k].root
                        && !self.away.contains(&k)
                    {
                        self.away.push(k);
                    }
                    continue;
                }
                if name.is_empty() || name.starts_with(b".") {
                    continue;
                }
                let Some((k, folder)) = self.folders.get(&id).cloned() else {
                    continue;
                };
                let path = folder.join(std::ffi::OsString::from_vec(name.to_vec()));
                if what & libc::IN_ISDIR != 0 {
                    if what & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 {
                        self.add(k, &path);
                    }
                    ours = true;
                } else if what & libc::IN_CREATE == 0 {
                    // (one that was only begun is told again when it's written)
                    ours |= is_supported_picture(&path) || is_supported_video(&path);
                }
            }
        }
        ours
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_folder_that_is_a_link_is_watched_too() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("drive/Trips/Deep")).unwrap();
        let root = d.path().join("OneDrive");
        std::os::unix::fs::symlink(d.path().join("drive"), &root).unwrap();
        let w = Watch::new(vec![Source::added(&root.to_string_lossy())]).unwrap();
        assert_eq!(w.folders.len(), 3);
    }

    #[test]
    fn says_when_photos_come_and_go() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Trips/Out")).unwrap();
        let mut s = Source::added(&root.to_string_lossy());
        s.skip = vec!["Trips/Out/".into()];
        let (say, told) = channel();
        let (ended, ends) = std::io::pipe().unwrap();
        let mut w = Watch::new(vec![s]).unwrap();
        let ms = Duration::from_millis;
        let t = std::thread::spawn(move || {
            // (busy the first time: asked again)
            let busy = std::cell::Cell::new(true);
            w.run(ended.as_raw_fd(), [ms(100), ms(1000), ms(50)], &|| {
                say.send(()).unwrap();
                !busy.replace(false)
            });
        });
        let soon = || told.recv_timeout(ms(3000)).is_ok();
        let never = || told.recv_timeout(ms(400)).is_err();
        std::fs::write(root.join("Trips/a.jpg"), "a").unwrap();
        assert!(soon() && soon() && never(), "a new one, and asked again");
        std::fs::write(root.join("Trips/a.txt"), "a").unwrap();
        std::fs::write(root.join("Trips/.b.jpg"), "a").unwrap();
        std::fs::write(root.join("Trips/Out/c.jpg"), "a").unwrap();
        assert!(never(), "nothing Photos shows");
        std::fs::create_dir(root.join("New")).unwrap();
        assert!(soon(), "a new folder");
        std::fs::write(root.join("New/d.mp4"), "a").unwrap();
        assert!(soon(), "a video in it");
        std::fs::rename(root.join("New/d.mp4"), root.join("e.mp4")).unwrap();
        assert!(soon(), "moved");
        std::fs::remove_file(root.join("e.mp4")).unwrap();
        assert!(soon(), "gone");
        drop(ends);
        t.join().unwrap();
    }

    #[test]
    fn a_drive_that_comes_later_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        // one that isn't there at all, and the empty folder that another drive will be in
        let roots = [dir.path().join("Stick/Photos"), dir.path().join("Disk")];
        std::fs::create_dir(&roots[1]).unwrap();
        let sources = roots.iter().map(|r| Source::added(&r.to_string_lossy()));
        let (say, told) = channel();
        let (ended, ends) = std::io::pipe().unwrap();
        let mut w = Watch::new(sources.collect()).unwrap();
        let ms = Duration::from_millis;
        let t = std::thread::spawn(move || {
            w.run(ended.as_raw_fd(), [ms(100), ms(1000), ms(50)], &|| {
                say.send(()).unwrap();
                true
            });
        });
        let soon = || told.recv_timeout(ms(3000)).is_ok();
        let never = || told.recv_timeout(ms(400)).is_err();
        assert!(never(), "nothing has come");
        for root in roots {
            std::fs::create_dir_all(root.join("Trips")).unwrap();
            assert!(soon() && never(), "it's there, and that's said once");
            std::fs::write(root.join("Trips/a.jpg"), "a").unwrap();
            assert!(soon() && never(), "and it's watched");
            std::fs::remove_dir_all(&root).unwrap();
            while told.recv_timeout(ms(400)).is_ok() {}
            std::fs::create_dir_all(root.join("Trips")).unwrap();
            assert!(soon(), "out, and in again");
            while told.recv_timeout(ms(400)).is_ok() {}
        }
        drop(ends);
        t.join().unwrap();
    }
}
