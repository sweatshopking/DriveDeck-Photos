// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rest of a Linux desktop, over D-Bus: the file manager, the folder picker and KDE's blur.

use std::path::{Path, PathBuf};

/// The desktop didn't answer, or not in a way that's understood.
fn no(e: zbus::Error) -> std::io::Error {
    std::io::Error::other(e)
}

/// Shows a file or folder in the file manager, picked out in its folder. Where no file manager
/// answers to that, its folder is opened instead. It can take a moment: never on the window's thread.
pub fn show_in_file_manager(path: &Path) {
    let Ok(uri) = url::Url::from_file_path(path) else {
        return;
    };
    let shown = zbus::blocking::Connection::session().is_ok_and(|c| {
        c.call_method(
            Some("org.freedesktop.FileManager1"),
            "/org/freedesktop/FileManager1",
            Some("org.freedesktop.FileManager1"),
            "ShowItems",
            &(vec![uri.as_str()], ""),
        )
        .is_ok()
    });
    if !shown && let Some(dir) = path.parent() {
        let _ = std::process::Command::new("xdg-open")
            .arg(dir)
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// How much memory programs can still have, in bytes, with what can be moved out of it.
pub fn free_memory() -> Option<u64> {
    let all = std::fs::read_to_string("/proc/meminfo").ok()?;
    let of = |name: &str| -> Option<u64> {
        let line = all.lines().find_map(|l| l.strip_prefix(name))?;
        line.split_whitespace().next()?.parse().ok()
    };
    Some((of("MemAvailable:")? + of("SwapFree:").unwrap_or(0)) * 1024)
}

/// Opens a web page, or a place like the trash, with what the desktop opens those with.
pub fn open_link(link: &str) {
    let _ = std::process::Command::new("xdg-open")
        .arg(link)
        .stderr(std::process::Stdio::null())
        .status();
}

/// The desktop's own trash.
pub fn open_bin() {
    open_link("trash:/");
}

/// The Pictures folder, whatever it's called here, if there is one of its own.
pub fn pictures() -> Option<PathBuf> {
    folder_of("XDG_PICTURES_DIR=", "Pictures")
}

pub fn downloads() -> Option<PathBuf> {
    folder_of("XDG_DOWNLOAD_DIR=", "Downloads")
}

/// Opens a file with its own app. False: there's none, or it couldn't.
pub fn open_file(file: &std::path::Path) -> bool {
    let Ok(mut c) = std::process::Command::new("xdg-open").arg(file).spawn() else {
        return false;
    };
    // (on some desktops it only ends when that app does, and that isn't waited for)
    for _ in 0..30 {
        if let Ok(Some(end)) = c.try_wait() {
            return end.success();
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    std::thread::spawn(move || c.wait());
    true
}

/// One of the folders in the home folder every desktop knows, whatever its name is here.
fn folder_of(which: &str, usually: &str) -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let list = drivedeck_core::core::config_home().join("user-dirs.dirs");
    let dir = std::fs::read_to_string(list)
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix(which))
                .map(|v| v.trim_matches('"').to_string())
        })
        .map_or_else(
            || home.join(usually),
            |v| match v.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(v),
            },
        );
    // (with no folder of its own, the list says the home folder: that's not only these)
    (dir != home && dir.is_dir()).then_some(dir)
}

/// This desktop asks for less movement (its accessibility settings, or animations turned off).
/// Not on the window's thread.
pub fn wants_calm() -> bool {
    let Ok(c) = zbus::blocking::Connection::session() else {
        return false;
    };
    let ask = |space: &str, key: &str| {
        let m = c
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "ReadOne",
                &(space, key),
            )
            .ok()?;
        m.body().deserialize::<zbus::zvariant::OwnedValue>().ok()
    };
    let reduced = ask("org.freedesktop.appearance", "reduced-motion")
        .and_then(|v| u32::try_from(v).ok())
        == Some(1);
    let off = ask("org.gnome.desktop.interface", "enable-animations")
        .and_then(|v| bool::try_from(v).ok())
        == Some(false);
    reduced || off
}

/// Asks KWin about its own blur effect, or to run it. It comes with KWin, so unlike add-ons it
/// always fits the version that's running. Only for this session: the user's own choice of
/// effects isn't touched. False where there's no KWin, or it can't (no graphics driver).
/// Not on the window's thread.
fn kwin_blur(ask: &str) -> bool {
    let Ok(c) = zbus::blocking::Connection::session() else {
        return false;
    };
    c.call_method(
        Some("org.kde.KWin"),
        "/Effects",
        Some("org.kde.kwin.Effects"),
        ask,
        &"blur",
    )
    .is_ok_and(|m| m.body().deserialize().unwrap_or(false))
}

pub fn blur_possible() -> bool {
    kwin_blur("isEffectSupported")
}

pub fn blur_on() -> bool {
    kwin_blur("isEffectLoaded") || kwin_blur("loadEffect")
}

/// Asks for a folder with the desktop's own picker. None: closed without picking one. It waits for
/// the answer: never on the window's thread.
pub fn pick_folder(title: &str) -> std::io::Result<Option<PathBuf>> {
    Ok(pick(title, None, false).map_err(no)?.into_iter().next())
}

/// Asks for photos and videos, as many as wanted. `names`: what the two choices of files are called.
pub fn pick_photos(title: &str, photos: &str, all: &str) -> std::io::Result<Vec<PathBuf>> {
    pick(title, Some([photos, all]), true).map_err(no)
}

/// The same for one of them.
pub fn pick_photo(title: &str, photos: &str, all: &str) -> std::io::Result<Option<PathBuf>> {
    Ok(pick(title, Some([photos, all]), false)
        .map_err(no)?
        .into_iter()
        .next())
}

/// What the desktop's portal was told.
pub enum Answer {
    Yes(std::collections::HashMap<String, zbus::zvariant::OwnedValue>),
    /// Closed, or not wanted.
    No,
    /// It couldn't do it.
    Failed,
}

/// Asks the portal something it answers once somebody has chosen. `with`: what's said along, from the
/// options it needs to have. It waits for the answer: never on the window's thread.
pub fn answered<B>(
    interface: &str,
    method: &str,
    with: impl FnOnce(std::collections::HashMap<&'static str, zbus::zvariant::Value<'static>>) -> B,
) -> zbus::Result<Answer>
where
    B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
{
    use std::collections::HashMap;
    use zbus::zvariant::{OwnedValue, Value};
    static ASKED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    let c = zbus::blocking::Connection::session()?;
    let me = c
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let n = ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let token = format!("ddphotos{}_{n}", std::process::id());
    // (listening before asking, or a quick answer would be missed)
    let request = zbus::blocking::Proxy::new(
        &c,
        PORTAL,
        format!("/org/freedesktop/portal/desktop/request/{me}/{token}"),
        "org.freedesktop.portal.Request",
    )?;
    let mut answers = request.receive_signal("Response")?;
    let options: HashMap<&str, Value> = HashMap::from([
        ("handle_token", Value::from(token)),
        ("modal", Value::from(true)),
    ]);
    c.call_method(
        Some(PORTAL),
        "/org/freedesktop/portal/desktop",
        Some(interface),
        method,
        &with(options),
    )?;
    let Some(answer) = answers.next() else {
        return Ok(Answer::Failed);
    };
    let (code, results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    Ok(match code {
        0 => Answer::Yes(results),
        1 => Answer::No,
        _ => Answer::Failed,
    })
}

fn pick(title: &str, files: Option<[&str; 2]>, many: bool) -> zbus::Result<Vec<PathBuf>> {
    use zbus::zvariant::Value;
    let answer = answered(
        "org.freedesktop.portal.FileChooser",
        "OpenFile",
        |mut options| {
            options.insert("directory", Value::from(files.is_none()));
            if let Some([photos, all]) = files {
                options.insert("multiple", Value::from(many));
                // (0: by name, 1: by kind)
                let filters: Vec<(String, Vec<(u32, String)>)> = vec![
                    (
                        photos.into(),
                        vec![(1, "image/*".into()), (1, "video/*".into())],
                    ),
                    (all.into(), vec![(0, "*".into())]),
                ];
                options.insert("filters", Value::from(filters));
            }
            ("", title, options)
        },
    )?;
    let Answer::Yes(mut results) = answer else {
        return Ok(Vec::new());
    };
    let uris: Vec<String> = match results.remove("uris") {
        Some(v) => v.try_into()?,
        None => Vec::new(),
    };
    Ok(uris
        .iter()
        .filter_map(|u| url::Url::parse(u).ok()?.to_file_path().ok())
        .collect())
}

/// Keeps the screen on while a video plays (and lets it sleep again when it doesn't).
pub fn awake(on: bool) {
    use std::sync::Mutex;
    use std::sync::mpsc::{Sender, channel};
    static ASK: Mutex<Option<Sender<bool>>> = Mutex::new(None);
    let mut ask = ASK.lock().unwrap_or_else(|e| e.into_inner());
    let to = ask.get_or_insert_with(|| {
        let (to, from) = channel();
        std::thread::spawn(move || {
            let name = "org.freedesktop.ScreenSaver";
            let at = "/org/freedesktop/ScreenSaver";
            let mut bus: Option<zbus::blocking::Connection> = None;
            let mut held: Option<u32> = None;
            while let Ok(on) = from.recv() {
                if on == held.is_some() {
                    continue;
                }
                if bus.is_none() {
                    bus = zbus::blocking::Connection::session().ok();
                }
                let Some(b) = &bus else { continue };
                held = if on {
                    let why = ("DriveDeck Photos", "Playing a video");
                    b.call_method(Some(name), at, Some(name), "Inhibit", &why)
                        .ok()
                        .and_then(|m| m.body().deserialize::<u32>().ok())
                } else {
                    if let Some(h) = held {
                        let _ = b.call_method(Some(name), at, Some(name), "UnInhibit", &h);
                    }
                    None
                };
            }
        });
        to
    });
    let _ = to.send(on);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With a pretend picker, on a bus of its own:
    /// `DDP_OWN_BUS=1 dbus-run-session -- cargo test picks_a_folder -- --ignored`
    #[test]
    #[ignore = "needs a session bus of its own"]
    fn picks_a_folder() {
        use std::collections::HashMap;
        use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
        assert!(
            std::env::var_os("DDP_OWN_BUS").is_some(),
            "never on the real desktop"
        );
        struct Portal;
        #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
        impl Portal {
            async fn open_file(
                &self,
                #[zbus(header)] h: zbus::message::Header<'_>,
                #[zbus(connection)] c: &zbus::Connection,
                _parent: &str,
                title: &str,
                options: HashMap<String, OwnedValue>,
            ) -> OwnedObjectPath {
                assert!(bool::try_from(&options["directory"]).unwrap());
                let token = <&str>::try_from(&options["handle_token"]).unwrap();
                let who = h
                    .sender()
                    .unwrap()
                    .trim_start_matches(':')
                    .replace('.', "_");
                let path = format!("/org/freedesktop/portal/desktop/request/{who}/{token}");
                let (code, uris) = match title {
                    "yes" => (0u32, vec!["file:///tmp/Zo%C3%AB%20B"]),
                    _ => (1, vec![]),
                };
                let results = HashMap::from([("uris", Value::from(uris))]);
                c.emit_signal(
                    None::<&str>,
                    path.as_str(),
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(code, results),
                )
                .await
                .unwrap();
                path.try_into().unwrap()
            }
        }
        let _portal = zbus::blocking::connection::Builder::session()
            .unwrap()
            .name("org.freedesktop.portal.Desktop")
            .unwrap()
            .serve_at("/org/freedesktop/portal/desktop", Portal)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(pick_folder("yes").unwrap(), Some("/tmp/Zoë B".into()));
        assert_eq!(pick_folder("no").unwrap(), None);
    }
}
