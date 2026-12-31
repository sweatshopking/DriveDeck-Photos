// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The picture a search looks at, wherever the photo is: the file on this computer, or, for one
//! that's only online, the small picture its service makes of it. The searches don't know which.
//! Those are only fetched once that's turned on, each once, never over a connection that's paid for by
//! how much goes through it, and never before something that's on screen.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use image::DynamicImage;

use crate::engine::thumbnailify::Thumbnailer;
use crate::engine::thumbs;
use crate::library::cloud::Far;
use crate::online;
use crate::storage::files;

/// What came of it.
pub enum Glance {
    Is(DynamicImage),
    /// It can't be shown at all.
    Never,
    /// Not now: a drive that isn't plugged in, no connection, or something this system lacks.
    Later,
}

impl Glance {
    /// What `look` makes of it; `none` for one that can't be shown. None: another time.
    pub fn look<T>(self, none: T, look: impl FnOnce(DynamicImage) -> T) -> Option<T> {
        match self {
            Glance::Is(i) => Some(look(i)),
            Glance::Never => Some(none),
            Glance::Later => None,
        }
    }
}

/// Small, as in the timeline: enough to tell what's in it. A video's too.
pub fn small(th: &Thumbnailer, file: &Path) -> Glance {
    if !file.exists() {
        return from_online(file, None);
    }
    if files::is_online_only(file) {
        return from_list(file);
    }
    if lacks(file) {
        return Glance::Later;
    }
    match thumbs::large(th, file).and_then(|f| image::open(f).ok()) {
        Some(i) => Glance::Is(i),
        None if th.is_failed(file) => Glance::Never,
        // (the photo is fine, but its small picture couldn't be kept; or the drive went)
        None => Glance::Later,
    }
}

/// All of a photo; of one that's only online, its preview.
pub fn whole(file: &Path) -> Glance {
    if !file.exists() {
        return from_online(file, None);
    }
    if files::is_online_only(file) {
        return from_list(file);
    }
    // (a damaged photo that trips the decoder counts as one that can't be shown)
    match thumbs::decode(file) {
        Some(i) => Glance::Is(i),
        None if !file.exists() || lacks(file) => Glance::Later,
        None => Glance::Never,
    }
}

/// A bigger one of a photo that `whole` had only a preview of. None: it had all there is.
pub fn bigger(file: &Path) -> Option<Glance> {
    (!file.exists()).then(|| from_online(file, Some(online::BIG)))
}

fn lacks(file: &Path) -> bool {
    crate::need::kind(file).is_some_and(|k| !crate::need::works(k))
}

/// Are photos that are only online looked at, too? (As it was last said: `set`.)
static ON: AtomicBool = AtomicBool::new(false);

pub fn set(on: bool) {
    ON.store(on, Ordering::SeqCst);
}

pub fn online_too() -> bool {
    ON.load(Ordering::SeqCst) && crate::settings::online()
}

fn from_online(file: &Path, big: Option<u32>) -> Glance {
    let Some(far) = online::far(file).filter(|_| online_too()) else {
        return Glance::Later;
    };
    fetched(far, big)
}

/// One that's in the folder and only online all the same: the server's picture of it, where there's an account to
/// ask. The file itself isn't touched.
fn from_list(file: &Path) -> Glance {
    match online::listed(file).filter(|_| online_too()) {
        Some(far) => fetched(far, None),
        None => Glance::Later,
    }
}

pub(crate) fn fetched(far: Far, big: Option<u32>) -> Glance {
    // (accounts that can't be reached, or want to be signed in to again: not asked for each photo)
    static LOST: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    let lost = || LOST.lock().unwrap_or_else(|e| e.into_inner());
    lost().retain(|l| l.1.elapsed() < Duration::from_secs(60));
    if lost().iter().any(|l| l.0 == far.account) {
        return Glance::Later;
    }
    for _ in 0..3 {
        match online::glimpse(&far, big) {
            Ok(i) => return i.map_or(Glance::Never, Glance::Is),
            // (asked to wait: this one too, or it would only be looked at the next time)
            Err(e) if matches!(e.status, 429 | 503) => {
                let from = Instant::now();
                while online_too() && online::busy() && from.elapsed() < Duration::from_secs(120) {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
            Err(e) => {
                if matches!(e.status, 0 | 401 | 403) {
                    lost().push((far.account, Instant::now()));
                }
                break;
            }
        }
    }
    Glance::Later
}

/// Is what's fetched for a search to wait: for what's on screen, for the service, or for a
/// connection that costs nothing?
pub fn holds() -> bool {
    online_too() && (online::busy() || metered())
}

/// Is this connection paid for by how much goes through it? (Windows or NetworkManager knows, or guesses, as
/// for a phone's; where there's none, nobody says so.)
pub fn metered() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((when, is)) = *last
        && when.elapsed() < Duration::from_secs(15)
    {
        return is;
    }
    #[cfg(target_os = "linux")]
    let ask = || -> zbus::Result<u32> {
        let bus = zbus::blocking::Connection::system()?;
        let at = "org.freedesktop.NetworkManager";
        let all = zbus::blocking::Proxy::new(&bus, at, "/org/freedesktop/NetworkManager", at)?;
        all.get_property("Metered")
    };
    #[cfg(target_os = "linux")]
    let is = ask().is_ok_and(is_metered);
    #[cfg(windows)]
    let is = cost().is_ok_and(is_paid_for);
    *last = Some((Instant::now(), is));
    is
}

#[cfg(windows)]
fn cost() -> windows::core::Result<u32> {
    use windows::Win32::Networking::NetworkListManager::{INetworkCostManager, NetworkListManager};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    let mut cost = 0;
    // SAFETY: COM is set up for this thread first (when it is already, that's fine), and `cost` outlives the call
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let all: INetworkCostManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
        all.GetCost(&mut cost, std::ptr::null())?;
    }
    Ok(cost)
}

/// So much a month (2), by how much (4), over what was paid for (0x10000), or abroad (0x40000).
#[cfg(any(windows, test))]
fn is_paid_for(cost: u32) -> bool {
    cost & (2 | 4 | 0x1_0000 | 0x4_0000) != 0
}

/// 1 is yes, and 3 is a guess that it is.
#[cfg(any(target_os = "linux", test))]
fn is_metered(said: u32) -> bool {
    matches!(said, 1 | 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (Not every Windows answers: a server may lack the service that knows. Then nothing is taken for paid for.)
    #[cfg(windows)]
    #[test]
    #[ignore = "asks this PC's network"]
    fn windows_says_what_the_connection_costs() {
        cost().unwrap();
        metered();
    }

    /// OneDrive's own program would fetch it: that's only done for somebody who opens it.
    #[cfg(windows)]
    #[test]
    fn a_placeholder_is_never_read() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.jpg");
        image::RgbImage::new(900, 600).save(&f).unwrap();
        let th = Thumbnailer::build(&d.path().join("cache"));
        crate::storage::files::tests::make_online_only(&f);
        assert!(matches!(small(&th, &f), Glance::Later));
        assert!(matches!(whole(&f), Glance::Later));
        assert!(
            thumbs::large(&th, &f).is_none() && !th.is_failed(&f),
            "tried again later"
        );
        assert!(crate::library::scan::read(&f, false).is_err());
        assert!(crate::copies::tests::sums(&f).iter().all(|ok| !ok));
        // it's here now (the mark goes when somebody opened it): all of it works
        let mut c = std::process::Command::new("attrib");
        assert!(c.arg("-o").arg(&f).status().unwrap().success());
        assert!(matches!(whole(&f), Glance::Is(_)) && thumbs::large(&th, &f).is_some());
        assert!(crate::library::scan::read(&f, false).is_ok());
        // and a small picture that was made before is still shown
        crate::storage::files::tests::make_online_only(&f);
        assert!(thumbs::large(&th, &f).is_some());
    }

    #[test]
    fn a_photo_that_isnt_here_is_looked_at_another_time() {
        let d = tempfile::tempdir().unwrap();
        let gone = d.path().join("a.jpg");
        assert!(matches!(whole(&gone), Glance::Later));
        assert!(matches!(bigger(&gone), Some(Glance::Later)));
        std::fs::write(&gone, "no photo").unwrap();
        assert!(matches!(whole(&gone), Glance::Never));
        assert!(bigger(&gone).is_none());
        image::RgbImage::new(4, 3).save(&gone).unwrap();
        assert_eq!(whole(&gone).look(0, |i| i.width()), Some(4));
        assert_eq!(Glance::Never.look(7, |_| 1), Some(7));
        assert!(is_metered(1) && is_metered(3) && !is_metered(0) && !is_metered(4));
        assert!(!is_paid_for(0) && !is_paid_for(1) && is_paid_for(2) && is_paid_for(0x4_0001));
    }
}
