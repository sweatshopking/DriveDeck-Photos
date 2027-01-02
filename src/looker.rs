// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Goes through the photos in the background, for a search that needs to have looked at each: gently,
//! on a few threads, not on battery, and one round at a time. What's looked for, and how it's kept, is
//! up to who starts it (content.rs, reading.rs).

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::library::people::ToLook;
use crate::people::{Place, on_battery_now, stand_back};

/// How it's going.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// What it needs is being fetched, 0 to 1.
    Fetching(f32),
    ToGo(usize),
    Waiting,
    Done,
    Problem(String),
}

pub struct Looker {
    run: AtomicU64,
    busy: AtomicBool,
    again: AtomicBool,
    places: Mutex<Vec<Place>>,
}

/// One go through the photos. It's over once `on` says no.
pub struct Round {
    of: &'static Looker,
    run: u64,
}

impl Looker {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Looker {
            run: AtomicU64::new(0),
            busy: AtomicBool::new(false),
            again: AtomicBool::new(false),
            places: Mutex::new(Vec::new()),
        }
    }

    /// Looks at what's in these places. While it's at it already, it just goes round again.
    pub fn start<T: Fn(News) + Send + 'static>(
        &'static self,
        places: Vec<Place>,
        look: impl Fn(&Round, &T) -> Result<(), String> + Send + 'static,
        tell: T,
    ) {
        *self.places.lock().unwrap_or_else(|e| e.into_inner()) = places;
        self.again.store(true, Ordering::SeqCst);
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(move || {
            loop {
                let round = Round {
                    of: self,
                    run: self.run.load(Ordering::SeqCst),
                };
                let mut fine = true;
                while self.again.swap(false, Ordering::SeqCst) && round.on() {
                    if let Err(e) = look(&round, &tell) {
                        crate::note!("looking at photos stopped: {e}");
                        tell(News::Problem(e));
                        fine = false;
                        break;
                    }
                }
                self.busy.store(false, Ordering::SeqCst);
                // (another start may have come just as this one ended)
                if self.again.load(Ordering::SeqCst) && !self.busy.swap(true, Ordering::SeqCst) {
                    continue;
                }
                if fine && round.on() {
                    tell(News::Done);
                }
                break;
            }
        });
    }

    /// Stops, and waits for it (a photo's time). Not on the window's thread.
    pub fn stop(&self) {
        // (each time round: one that was started again meanwhile stops too)
        loop {
            self.run.fetch_add(1, Ordering::SeqCst);
            self.again.store(false, Ordering::SeqCst);
            if !self.busy.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Round {
    pub fn on(&self) -> bool {
        self.of.run.load(Ordering::SeqCst) == self.run
    }

    /// Fetches what it needs first. False: it was stopped meanwhile.
    pub fn fetch(
        &self,
        tell: &impl Fn(News),
        get: impl FnOnce(&mut dyn FnMut(f32) -> bool) -> Result<(), String>,
    ) -> Result<bool, String> {
        let mut said = -1.0;
        get(&mut |far| {
            if far - said >= 0.01 {
                said = far;
                tell(News::Fetching(far));
            }
            self.on()
        })?;
        Ok(self.on())
    }

    /// Those that are in its places, and where they are.
    pub fn there(&self, all: Vec<ToLook>) -> Vec<(ToLook, PathBuf)> {
        let places: HashMap<String, (PathBuf, Vec<String>)> = {
            let p = self.of.places.lock().unwrap_or_else(|e| e.into_inner());
            p.iter()
                .map(|(a, r, k)| (a.clone(), (r.clone(), k.clone())))
                .collect()
        };
        all.into_iter()
            .filter_map(|t| {
                let (root, out) = places.get(&t.account)?;
                let left_out = crate::storage::sources::is_out(out, &t.path);
                let file = root.join(&t.path);
                (!left_out).then_some((t, file))
            })
            .collect()
    }

    /// Looks at each, and hands over what came of it, a few at a time and on this thread. `look`
    /// says None for one that's to be looked at another time.
    pub fn each<R: Send>(
        &self,
        todo: &[(ToLook, PathBuf)],
        tell: &impl Fn(News),
        look: impl Fn(&Path) -> Option<R> + Sync,
        mut keep: impl FnMut(Vec<(&ToLook, R)>) -> Result<(), String>,
    ) -> Result<(), String> {
        const TOGETHER: usize = 32;
        tell(News::ToGo(todo.len()));
        let next = AtomicUsize::new(0);
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get() / 4)
            .clamp(1, 4);
        let (send, seen) = mpsc::sync_channel::<(usize, Option<R>)>(TOGETHER);
        std::thread::scope(|s| {
            // (its own here: should this end early, the threads see that nobody listens any more)
            let seen = seen;
            for _ in 0..threads {
                let (send, next, look) = (send.clone(), &next, &look);
                s.spawn(move || {
                    stand_back();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((t, file)) = todo.get(i) else { break };
                        let mut now = true;
                        while self.on() && now && waits(t.online) {
                            // (something new may be here already: that doesn't wait for the connection)
                            now = !(t.online && self.of.again.load(Ordering::SeqCst));
                            std::thread::sleep(Duration::from_millis(if now { 1000 } else { 0 }));
                        }
                        let one = now.then(|| {
                            // (one that trips something doesn't end it for all the others)
                            catch_unwind(AssertUnwindSafe(|| look(file))).ok()?
                        });
                        let one = one.flatten();
                        if !self.on() || send.send((i, one)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(send);
            let (mut some, mut left) = (Vec::new(), todo.len());
            let (mut said, mut kept) = (Instant::now(), Instant::now());
            let mut hand_over = |some: &mut Vec<(&ToLook, R)>| {
                if some.is_empty() || !self.on() {
                    return Ok(());
                }
                keep(std::mem::take(some))
            };
            loop {
                match seen.recv_timeout(Duration::from_secs(1)) {
                    Ok((i, r)) => {
                        left -= 1;
                        some.extend(r.map(|r| (&todo[i].0, r)));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                // (some take seconds each: what's done isn't lost when Photos is closed)
                if some.len() >= TOGETHER || kept.elapsed() > Duration::from_secs(5) {
                    kept = Instant::now();
                    hand_over(&mut some)?;
                }
                if said.elapsed() > Duration::from_millis(900) {
                    said = Instant::now();
                    tell(if on_battery_now() {
                        News::Waiting
                    } else {
                        News::ToGo(left)
                    });
                }
            }
            hand_over(&mut some)
        })
    }
}

/// Not now: it runs on its battery; or one that has to be fetched, and the connection isn't free.
fn waits(online: bool) -> bool {
    on_battery_now() || online && crate::glance::holds()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn todo(n: i64) -> Vec<ToLook> {
        (0..n)
            .map(|i| ToLook {
                item: i,
                account: "a".into(),
                path: format!("{}/{i}.jpg", if i % 2 == 0 { "in" } else { "out" }),
                modified: 1,
                online: false,
            })
            .collect()
    }

    #[test]
    fn each_is_looked_at_once_and_left_out_ones_never() {
        static ONE: Looker = Looker::new();
        let (send, news) = mpsc::channel();
        let (got, all) = mpsc::channel();
        let places = vec![("a".into(), PathBuf::from("/r"), vec!["out/".into()])];
        ONE.start(
            places,
            move |r, tell| {
                let todo = r.there(todo(200));
                assert_eq!(todo.len(), 100);
                r.each(
                    &todo,
                    tell,
                    |f| (!f.ends_with("4.jpg")).then(|| f.to_path_buf()),
                    |some| {
                        some.into_iter()
                            .for_each(|(t, f)| got.send((t.item, f)).unwrap());
                        Ok(())
                    },
                )
            },
            move |n| drop(send.send(n)),
        );
        while news.recv_timeout(Duration::from_secs(30)).unwrap() != News::Done {}
        let mut ids: Vec<i64> = all.try_iter().map(|g| g.0).collect();
        ids.sort_unstable();
        // (all the even ones but 4 itself, which wasn't ready)
        assert_eq!(ids.len(), 99);
        assert!(!ids.contains(&4) && ids.contains(&14));
    }

    #[test]
    fn stopping_waits_and_what_went_wrong_is_told() {
        static ONE: Looker = Looker::new();
        let (send, news) = mpsc::channel();
        ONE.start(
            Vec::new(),
            |_, _| Err("no".into()),
            move |n| drop(send.send(n)),
        );
        assert_eq!(
            news.recv_timeout(Duration::from_secs(9)).unwrap(),
            News::Problem("no".into())
        );
        ONE.stop();
        assert!(!ONE.busy.load(Ordering::SeqCst));
        assert!(news.recv().is_err(), "nothing more is told");
    }
}
