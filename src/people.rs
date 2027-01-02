// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Looks for faces in the background, once People is turned on: gently, on this PC only, and not
//! while it runs on its battery.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use image::RgbaImage;

use crate::engine::{faces, pets, thumbs};
use crate::library::Library;
use crate::library::people::{Before, ToLook};

/// An account, its folder on this PC, and the folders in it that are left out.
pub type Place = (String, PathBuf, Vec<String>);

/// How it's going.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// The files it needs are being fetched, 0 to 1.
    Fetching(f32),
    /// Photos still to look at.
    ToGo(usize),
    Waiting,
    /// Groups changed.
    Found,
    Done,
    Problem(String),
}

static RUN: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
static AFRESH: AtomicBool = AtomicBool::new(false);
/// What's being gone through isn't right any more (a folder was left out, say): on to a new round.
static CHANGED: AtomicBool = AtomicBool::new(false);
static PLACES: Mutex<Vec<Place>> = Mutex::new(Vec::new());

/// Pictures in the window's queue with a number below this are faces (`face_key`).
pub const FACES: i64 = i64::MIN / 2;
static COVERS: Mutex<Option<HashMap<i64, [f32; 4]>>> = Mutex::new(None);

/// Looks at the photos of these places that weren't looked at yet. While it's at it already, it
/// just goes round again.
pub fn start(library: PathBuf, mut places: Vec<Place>, tell: impl Fn(News) + Send + 'static) {
    places.sort();
    let others = {
        let mut now = PLACES.lock().unwrap();
        let others = *now != places;
        *now = places;
        others
    };
    if others || AFRESH.load(Ordering::SeqCst) {
        CHANGED.store(true, Ordering::SeqCst);
    }
    AGAIN.store(true, Ordering::SeqCst);
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            let run = RUN.load(Ordering::SeqCst);
            while AGAIN.swap(false, Ordering::SeqCst) && on(run) {
                if let Err(e) = look(&library, run, &tell) {
                    crate::note!("looking for people stopped: {e}");
                    tell(News::Problem(e));
                    break;
                }
            }
            BUSY.store(false, Ordering::SeqCst);
            // (another start may have come just as this one ended: it saw this one still busy, so
            // it's done here, unless one after it has begun its own)
            if AGAIN.load(Ordering::SeqCst) && !BUSY.swap(true, Ordering::SeqCst) {
                continue;
            }
            if on(run) {
                tell(News::Done);
            }
            break;
        }
    });
}

/// The next `start` puts everyone together from the start, keeping the names.
pub fn afresh() {
    AFRESH.store(true, Ordering::SeqCst);
}

/// Files are being changed (more than 0: how many times): the drive is left to that.
pub static HOLD: AtomicUsize = AtomicUsize::new(0);

/// Stops, and waits for it (a photo's time). Not on the window's thread.
pub fn stop() {
    // (each time round: one that was started again meanwhile stops too)
    loop {
        RUN.fetch_add(1, Ordering::SeqCst);
        AGAIN.store(false, Ordering::SeqCst);
        if !BUSY.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn on(run: u64) -> bool {
    RUN.load(Ordering::SeqCst) == run
}

fn look(library: &Path, run: u64, tell: &(impl Fn(News) + Send)) -> Result<(), String> {
    let dir = faces::folder();
    if !faces::ready(&dir) {
        let mut said = -1.0;
        faces::fetch(&dir, &mut |far| {
            if far - said >= 0.01 {
                said = far;
                tell(News::Fetching(far));
            }
            on(run)
        })?;
        if !on(run) {
            return Ok(());
        }
    }
    let no = |e: rusqlite::Error| e.to_string();
    let lib = Library::open(library).map_err(no)?;
    CHANGED.store(false, Ordering::SeqCst);
    let places: HashMap<String, (PathBuf, Vec<String>)> = {
        let p = PLACES.lock().unwrap();
        p.iter()
            .map(|(a, r, k)| (a.clone(), (r.clone(), k.clone())))
            .collect()
    };
    if AFRESH.swap(false, Ordering::SeqCst) {
        lib.sort_again(|account, path| {
            places
                .get(account)
                .is_none_or(|(_, out)| crate::storage::sources::is_out(out, path))
        })
        .map_err(no)?;
        tell(News::Found);
    }
    let todo: Vec<(ToLook, PathBuf)> = lib
        .to_look(crate::glance::online_too())
        .map_err(no)?
        .into_iter()
        .filter_map(|t| {
            let (root, out) = places.get(&t.account)?;
            let left_out = crate::storage::sources::is_out(out, &t.path);
            let file = root.join(&t.path);
            (!left_out).then_some((t, file))
        })
        .collect();
    if todo.is_empty() {
        // (some may be waiting to be sorted: a change was taken back)
        if lib.sort_faces().map_err(no)? {
            tell(News::Found);
        }
        return Ok(());
    }
    tell(News::ToGo(todo.len()));
    let finder = (faces::Finder::open(&dir)?, pets::Finder::open(&dir)?);
    let next = AtomicUsize::new(0);
    // (each thread holds one whole photo: a few at a time)
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get() / 4)
        .clamp(1, 4);
    let (send, found) = mpsc::sync_channel::<(usize, Option<Vec<faces::Face>>)>(16);
    std::thread::scope(|s| {
        // (its own here: when this ends early, on an error, the threads see that nobody listens
        // any more. Else they'd wait for ever, and so would `stop`)
        let found = found;
        for _ in 0..threads {
            let (send, next, todo, finder) = (send.clone(), &next, &todo, &finder);
            s.spawn(move || {
                stand_back();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((t, file)) = todo.get(i) else { break };
                    let same = || on(run) && !CHANGED.load(Ordering::SeqCst);
                    while same() && on_battery() {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                    // (something new may be here already: that doesn't wait for the connection)
                    let new = || AGAIN.load(Ordering::SeqCst);
                    while same() && !new() && t.online && crate::glance::holds() {
                        std::thread::sleep(Duration::from_secs(1));
                    }
                    while same() && HOLD.load(Ordering::SeqCst) > 0 {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    if !same() {
                        break;
                    }
                    let later = t.online && new() && crate::glance::holds();
                    let seen = (!later).then(|| look_at(finder, file)).flatten();
                    if send.send((i, seen)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        let (mut some, mut left) = (Vec::new(), todo.len());
        let (mut said, mut sorted) = (Instant::now(), Instant::now());
        let keep = |some: &mut Vec<(usize, Vec<faces::Face>)>| {
            if some.is_empty() || !on(run) {
                return Ok(());
            }
            lib.batch(|l| {
                some.drain(..)
                    .try_for_each(|(i, f)| l.put_faces(&todo[i].0, &f))
            })
        };
        let mut waiting = false;
        loop {
            match found.recv_timeout(Duration::from_secs(1)) {
                Ok((i, f)) => {
                    left -= 1;
                    some.extend(f.map(|f| (i, f)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if some.len() >= 16 {
                keep(&mut some).map_err(no)?;
            }
            let wait = on_battery_now();
            if said.elapsed() > Duration::from_millis(900) || wait != waiting {
                (said, waiting) = (Instant::now(), wait);
                tell(if wait {
                    News::Waiting
                } else {
                    News::ToGo(left)
                });
            }
            // (often at first, when it's all new; then now and again)
            let pause = Duration::from_secs(if todo.len() - left < 400 { 4 } else { 20 });
            if sorted.elapsed() > pause {
                keep(&mut some).map_err(no)?;
                if on(run) && lib.sort_faces().map_err(no)? {
                    tell(News::Found);
                }
                sorted = Instant::now();
            }
        }
        keep(&mut some).map_err(no)?;
        if on(run) && lib.sort_faces().map_err(no)? {
            tell(News::Found);
        }
        Ok(())
    })
}

/// The faces and pets of one photo; none where it can't be read. None: it isn't there (a drive that's not
/// plugged in), so it's looked at another time.
fn look_at((faces, pets): &(faces::Finder, pets::Finder), file: &Path) -> Option<Vec<faces::Face>> {
    // (its own room: what's on screen never waits for this)
    static ROOM: thumbs::Room = thumbs::Room::new(50_000_000);
    let _place = ROOM.for_photo(file);
    crate::glance::whole(file).look(Vec::new(), |i| {
        let i = as_looked_at(i);
        let mut all = faces.faces(&i).unwrap_or_default();
        all.extend(pets.pets(&i).unwrap_or_default());
        all
    })
}

fn as_looked_at(i: image::DynamicImage) -> image::RgbImage {
    let most = crate::engine::faces::LOOK;
    match i.width().max(i.height()) > most {
        true => i.thumbnail(most, most).to_rgb8(),
        false => i.to_rgb8(),
    }
}

/// How many times it was all forgotten. Held while something is added, so that nothing is after that.
static FORGOTTEN: Mutex<u64> = Mutex::new(0);

/// These are two: the one you pointed at, in parts of the photo, is somebody of their own. Who they
/// are is sorted out at once. Takes a moment, so never on the window's thread. None: there's nothing
/// to see them in, as the photo is gone.
pub fn point_out(
    library: &Path,
    item: i64,
    file: &Path,
    pet: bool,
    at: (f32, f32),
) -> Result<Option<Before>, String> {
    let forgotten = || FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner());
    let began = *forgotten();
    let dir = faces::folder();
    let no = |e: rusqlite::Error| e.to_string();
    let lib = Library::open(library).map_err(no)?;
    let mut known = lib.faces_in(item).map_err(no)?;
    known.retain(|k| (k.2 != faces::Kind::Person) == pet);
    let found = crate::glance::whole(file).look(None, |i| {
        let i = as_looked_at(i);
        Some(if pet {
            let all: Vec<_> = known.iter().map(|k| (k.1, k.2)).collect();
            pets::Finder::open(&dir).and_then(|f| f.pointed(&i, at, &all))
        } else {
            let all: Vec<_> = known.iter().map(|k| k.1).collect();
            faces::Finder::open(&dir).and_then(|f| Ok((f.pointed(&i, at, &all)?, None)))
        })
    });
    let Some(found) = found.flatten() else {
        return Ok(None);
    };
    let (one, other) = found?;
    let other = other.map(|(i, f)| (known[i].0, known[i].1, f));
    let now = forgotten();
    if *now != began {
        return Ok(None);
    }
    let mut before = lib.add_face(item, &one, other).map_err(no)?;
    if let Some(b) = &mut before {
        // (not now: then the next round sorts them)
        let _ = lib.sort_after(b);
    }
    Ok(before)
}

/// Everything else goes first.
#[cfg(windows)]
pub(crate) fn stand_back() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE,
    };
    // SAFETY: only changes this thread's own place in the line
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE) };
}

/// Everything else goes first.
#[cfg(target_os = "linux")]
pub(crate) fn stand_back() {
    // SAFETY: only changes this thread's own place in the line (on Linux "0" is the thread)
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
}

#[cfg(target_os = "linux")]
fn on_battery() -> bool {
    battery_in(Path::new("/sys/class/power_supply"))
}

#[cfg(windows)]
fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut now = SYSTEM_POWER_STATUS::default();
    // SAFETY: it fills in what's ours. (0: not plugged in; a PC without a battery says 1 or 255)
    unsafe { GetSystemPowerStatus(&mut now) != 0 && now.ACLineStatus == 0 }
}

#[cfg(target_os = "linux")]
fn battery_in(supplies: &Path) -> bool {
    let read = |p: &Path, n: &str| std::fs::read_to_string(p.join(n)).unwrap_or_default();
    let (mut plugged, mut battery) = (false, false);
    for e in std::fs::read_dir(supplies).into_iter().flatten().flatten() {
        let p = e.path();
        // (a mouse's or a controller's battery isn't the PC's)
        if read(&p, "scope").trim() == "Device" {
            continue;
        }
        match read(&p, "type").trim() {
            "Mains" | "USB" => plugged |= read(&p, "online").trim() == "1",
            "Battery" => battery = true,
            _ => {}
        }
    }
    // (a desktop PC has no battery, but its USB-C ports are listed: with nothing charging it)
    battery && !plugged
}

/// The same, asked for at most every few seconds.
pub(crate) fn on_battery_now() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    match *last {
        Some((when, b)) if when.elapsed() < Duration::from_secs(2) => b,
        _ => {
            let b = on_battery();
            *last = Some((Instant::now(), b));
            b
        }
    }
}

fn covers() -> PathBuf {
    drivedeck_core::core::cache_home().join("drivedeck-photos/faces")
}

/// The number a face has among the window's pictures; where it is in its photo is noted.
pub fn face_key(face: i64, at: [f32; 4]) -> i64 {
    let key = i64::MIN + face;
    let mut c = COVERS.lock().unwrap();
    c.get_or_insert_default().insert(key, at);
    key
}

/// Where to cut out a pet: it's all of the animal that was found, and its head is mostly up.
pub fn pet_face([x, y, w, h]: [f32; 4]) -> [f32; 4] {
    [x + w * 0.2, y + h * 0.08, w * 0.6, h * 0.6]
}

/// A face cut out of its photo, kept for the next time.
pub fn cover(key: i64, photo: &Path) -> Option<RgbaImage> {
    let at = *COVERS.lock().unwrap().as_ref()?.get(&key)?;
    let mut h = DefaultHasher::new();
    photo.hash(&mut h);
    at.map(f32::to_bits).hash(&mut h);
    let changed = std::fs::metadata(photo).and_then(|m| m.modified()).ok();
    changed.hash(&mut h);
    // (only online: cut from its preview)
    let far = match changed {
        Some(_) => None,
        None => Some(crate::online::far(photo)?),
    };
    let file = covers().join(format!("{:016x}.png", h.finish()));
    if let Ok(i) = image::open(&file) {
        return Some(i.to_rgba8());
    }
    let img = match &far {
        Some(f) => image::open(crate::online::preview(f).ok()?).ok()?,
        // (one that would be fetched for it waits)
        None if crate::storage::files::is_online_only(photo) => return None,
        None => thumbs::decode(photo)?,
    };
    let (x, y, side) = square(at, img.width(), img.height());
    let cut = img
        .crop_imm(x, y, side, side)
        .resize_exact(264, 264, image::imageops::FilterType::Triangle)
        .to_rgba8();
    let _ = std::fs::create_dir_all(covers());
    let _ = cut.save(&file);
    Some(cut)
}

/// A square around a face, with some room, inside the photo.
fn square(at: [f32; 4], w: u32, h: u32) -> (u32, u32, u32) {
    let (fw, fh) = (at[2] * w as f32, at[3] * h as f32);
    let side = ((fw.max(fh) * 1.6) as u32).clamp(1, w.min(h));
    let to =
        |mid: f32, long: u32| ((mid - side as f32 / 2.0).round().max(0.0) as u32).min(long - side);
    let x = to(at[0] * w as f32 + fw / 2.0, w);
    // (a little higher: hair rather than neck)
    let y = to(at[1] * h as f32 + fh * 0.45, h);
    (x, y, side)
}

/// Leaves nothing of the faces: groups, names, pictures, and the day's copy that has them too.
pub fn forget(library: &Path) -> Result<(), String> {
    stop();
    let mut forgotten = FORGOTTEN.lock().unwrap_or_else(|e| e.into_inner());
    *forgotten += 1;
    // (a round that's bringing names in ends first)
    let _alone = crate::results::alone();
    let lib = Library::open(library).map_err(|e| e.to_string())?;
    lib.forget_people().map_err(|e| e.to_string())?;
    *COVERS.lock().unwrap() = None;
    let yours = crate::library::yours::beside(library);
    let _ = std::fs::remove_file(yours.with_extension("copy.sqlite"));
    let _ = std::fs::remove_file(crate::results::before(library));
    for file in [library.to_path_buf(), yours] {
        // (damaged ones that were put aside)
        for end in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}.old{end}", file.display()));
        }
    }
    // (a new copy, without them)
    crate::library::yours::check(library);
    match std::fs::remove_dir_all(covers()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_pc_with_a_battery_runs_on_it() {
        let d = tempfile::tempdir().unwrap();
        let put = |name: &str, files: &[(&str, &str)]| {
            let p = d.path().join(name);
            std::fs::create_dir_all(&p).unwrap();
            for (f, text) in files {
                std::fs::write(p.join(f), format!("{text}\n")).unwrap();
            }
        };
        assert!(!battery_in(d.path()), "nothing listed");
        put("ucsi", &[("type", "USB"), ("online", "0")]);
        put("mouse", &[("type", "Battery"), ("scope", "Device")]);
        assert!(!battery_in(d.path()), "a desktop with a USB-C port");
        put("BAT0", &[("type", "Battery")]);
        assert!(battery_in(d.path()), "a laptop, unplugged");
        put("ucsi", &[("type", "USB"), ("online", "1")]);
        assert!(!battery_in(d.path()), "charging over USB-C");
    }

    #[test]
    fn a_face_is_cut_out_inside_its_photo() {
        assert_eq!(square([0.4, 0.4, 0.1, 0.2], 1000, 500), (370, 165, 160));
        // at the edge, and bigger than the photo
        assert_eq!(square([0.0, 0.0, 0.1, 0.2], 1000, 500), (0, 0, 160));
        assert_eq!(square([0.0, 0.0, 1.0, 1.0], 300, 200), (50, 0, 200));
    }
}
