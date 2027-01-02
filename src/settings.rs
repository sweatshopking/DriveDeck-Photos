// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos' own settings (never DriveDeck's: those are only ever read).

use serde_json::{Value, json};
use std::path::PathBuf;

/// What the library stands on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Background {
    /// See-through, what's behind the window blurred (solid where the desktop can't).
    #[default]
    Glass,
    /// The photos' own light, blurred.
    Glow,
    /// Plain, for true colours.
    Dark,
}

impl Background {
    pub const ALL: [Self; 3] = [Self::Glass, Self::Glow, Self::Dark];

    pub fn id(self) -> &'static str {
        match self {
            Self::Glass => "glass",
            Self::Glow => "glow",
            Self::Dark => "dark",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == s)
    }

    /// The next one the button goes to; glass only where it works.
    pub fn next(self, glass: bool) -> Self {
        match self {
            Self::Glass => Self::Glow,
            Self::Glow => Self::Dark,
            Self::Dark if glass => Self::Glass,
            Self::Dark => Self::Glow,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    /// The window as it was left: how wide and tall, and whether it filled the screen.
    pub window: Option<(f32, f32, bool)>,
    /// How loud videos are (0 to 1; None: as loud as it comes), and whether their sound is off.
    pub volume: Option<f32>,
    pub muted: bool,
    /// How tall the timeline's rows are (None: as they come).
    pub row: Option<f32>,
    pub background: Background,
    /// Glass was picked by hand, so KDE's blur may be switched on for it when nothing blurs.
    pub glass_picked: bool,
    /// Show maps in the viewer. Off until asked for: fetching one tells OpenStreetMap's server
    /// roughly where the photo was taken.
    pub maps: bool,
    /// Ask OpenStreetMap for the exact place of a photo that's opened. Off until asked for, like maps.
    pub exact_places: bool,
    /// Don't look for newer versions of Photos.
    pub no_updates: bool,
    /// The whole world's list of places was turned off: it isn't fetched by itself.
    pub no_world: bool,
    /// Never connect to anything.
    pub offline: bool,
    /// No "On this day" above the timeline: never, or not on this day any more ("2026-12-22").
    pub no_memories: bool,
    /// What's found in the photos goes to your other computers, through OneDrive. Off until asked for.
    pub share_results: bool,
    /// The first steps are still to be shown: set when Photos opens for the first time.
    pub welcome: bool,
    pub memories_seen: Option<String>,
    /// How long the slideshow shows each photo.
    pub slide_seconds: Option<u32>,
    /// Saving copies: as PNG, which of the sizes, without the place, and where to.
    pub copy_png: bool,
    pub copy_size: u64,
    pub copy_no_place: bool,
    pub copy_folder: Option<String>,
    /// Every shot of a burst by itself in the timeline.
    pub no_stacks: bool,
    /// What leaves the timeline, without being deleted.
    pub hide_screenshots: bool,
    pub hide_documents: bool,
    /// The albums: 0 by name, 1 the newest first, 2 your own order.
    pub album_order: u64,
    /// After how many minutes the private place closes by itself when nothing is touched (None: as it
    /// comes, 0: never).
    pub private_minutes: Option<u32>,
    /// Find photos by what's in them. Off until asked for.
    pub content: bool,
    /// Find photos by the words in them. Off until asked for.
    pub reading: bool,
    /// The searches look at photos that are only online too: a small picture of each is fetched
    /// once. Off until asked for.
    pub look_online: bool,
    /// Find the people in the photos. Off until asked for.
    pub people: bool,
    /// DriveDeck accounts that are turned off here, by their settings folder.
    pub accounts_off: Vec<String>,
    /// Stars and tags go into the photos' own files too. Off until asked for.
    pub marks_in_files: bool,
    /// Folders on this computer added by hand.
    pub folders: Vec<String>,
    /// Folders left out: (account or added folder, "Trips/North/").
    pub left_out: Vec<(String, String)>,
    /// Another Nominatim server than OpenStreetMap's own (only ever read: set by hand).
    pub place_server: Option<String>,
}

fn file() -> PathBuf {
    drivedeck_core::core::config_home().join("drivedeck-photos/settings.json")
}

/// May Photos go online? Asked right before each thing that would, wherever it is, so nothing can
/// slip past: the setting is read as it is now.
pub fn online() -> bool {
    may_go_online(std::fs::read_to_string(file()))
}

/// (Settings that are there but can't be read may say not to: then it's no.)
fn may_go_online(text: std::io::Result<String>) -> bool {
    match text {
        Ok(t) if t.trim().is_empty() => true,
        Ok(t) => {
            serde_json::from_str::<Value>(&t).is_ok_and(|v| v.is_object()) && !from_json(&t).offline
        }
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// The settings that are the same on any computer. Not what may go online, what's looked for in the
/// photos, or where things are.
const PORTABLE: [&str; 10] = [
    "background",
    "no_memories",
    "slide_seconds",
    "copy_png",
    "copy_size",
    "copy_no_place",
    "no_stacks",
    "hide_screenshots",
    "hide_documents",
    "album_order",
];

/// Those of them that aren't as they come.
pub fn portable(s: &Settings) -> std::collections::BTreeMap<String, Value> {
    let (now, plain) = (with(json!({}), s), with(json!({}), &Settings::default()));
    PORTABLE
        .iter()
        .filter(|k| now[**k] != plain[**k])
        .map(|k| (k.to_string(), now[*k].clone()))
        .collect()
}

/// Changes one of them. None: as it comes.
pub fn take(s: &mut Settings, name: &str, v: Option<Value>) {
    if PORTABLE.contains(&name) {
        let mut all = with(json!({}), s);
        all[name] = v.unwrap_or_else(|| with(json!({}), &Settings::default())[name].clone());
        // (only that one: some of the others are in the file and not in here)
        let new = from_json(&all.to_string());
        s.background = new.background;
        s.no_memories = new.no_memories;
        s.slide_seconds = new.slide_seconds;
        s.copy_png = new.copy_png;
        s.copy_size = new.copy_size;
        s.copy_no_place = new.copy_no_place;
        s.no_stacks = new.no_stacks;
        s.hide_screenshots = new.hide_screenshots;
        s.hide_documents = new.hide_documents;
        s.album_order = new.album_order;
    }
}

/// The last settings that could be read: they count while the file is broken (it's being edited).
static GOOD: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Are the first steps to be shown? Only to who is new here, and until they were seen or skipped.
pub fn welcome() -> bool {
    let mut s = load();
    if new_here(&file()) {
        s.welcome = true;
        save(&s);
    }
    s.welcome
}

/// (a file that can't be looked at is there)
fn new_here(file: &std::path::Path) -> bool {
    matches!(file.try_exists(), Ok(false))
}

pub fn welcomed() {
    let mut s = load();
    if s.welcome {
        s.welcome = false;
        save(&s);
    }
}

pub fn load() -> Settings {
    from_json(&good(std::fs::read_to_string(file()).ok(), &GOOD))
}

fn is_whole(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.is_object())
}

fn good(text: Option<String>, last: &std::sync::Mutex<Option<String>>) -> String {
    let mut last = last.lock().unwrap_or_else(|e| e.into_inner());
    match text {
        Some(t) if is_whole(&t) => last.insert(t).clone(),
        Some(t) if !t.trim().is_empty() => last.clone().unwrap_or(t),
        _ => "{}".into(),
    }
}

/// For the start: settings that can't be read (a comma forgotten while editing them by hand) are
/// kept beside the new ones. Says where, and whether Photos stays offline: it does unless the old
/// ones clearly say it needn't.
pub fn keep_broken() -> Option<(PathBuf, bool)> {
    keep_if_broken(&file())
}

fn keep_if_broken(f: &std::path::Path) -> Option<(PathBuf, bool)> {
    let text = std::fs::read(f).ok()?;
    if text.trim_ascii().is_empty()
        || serde_json::from_slice::<Value>(&text).is_ok_and(|v| v.is_object())
    {
        return None;
    }
    let kept = f.with_file_name("settings-broken.json");
    let words = String::from_utf8_lossy(&text);
    let clear = words.split("\"offline\"").skip(1).all(|r| {
        let r = r.trim_start().trim_start_matches(':');
        r.trim_start().starts_with("false")
    }) && words.contains("\"offline\"");
    // (the new ones first go beside: there's no moment without any)
    let new = f.with_file_name("settings-new.json");
    if !clear {
        let text = json!({ "offline": true }).to_string();
        drivedeck_core::core::atomic_write(&new, text.as_bytes()).ok()?;
    }
    // (a copy, then the new ones in its place)
    std::fs::copy(f, &kept).ok()?;
    if clear {
        std::fs::remove_file(f).ok()?;
    } else {
        std::fs::rename(&new, f).ok()?;
    }
    Some((kept, !clear))
}

fn from_json(text: &str) -> Settings {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let list = |key: &str| -> Vec<String> {
        let all = v.get(key).and_then(Value::as_array);
        all.into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect()
    };
    Settings {
        accounts_off: list("accounts_off"),
        folders: list("folders"),
        left_out: v
            .get("left_out")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            // (never an empty folder: that would be everything)
            .filter_map(|x| {
                let f = x["folder"].as_str().filter(|f| !f.is_empty())?;
                Some((x["in"].as_str()?.to_string(), f.to_string()))
            })
            .collect(),
        row: v.get("row").and_then(Value::as_f64).map(|r| r as f32),
        background: v
            .get("background")
            .and_then(Value::as_str)
            .and_then(Background::parse)
            .unwrap_or_default(),
        glass_picked: v
            .get("glass_picked")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        window: v.get("window").and_then(|w| {
            let side = |n: &str| Some(w.get(n)?.as_f64()? as f32);
            let full = w.get("full").and_then(Value::as_bool).unwrap_or(false);
            Some((side("width")?, side("height")?, full))
        }),
        share_results: v["share_results"].as_bool().unwrap_or(false),
        welcome: v["welcome"].as_bool().unwrap_or(false),
        no_memories: v
            .get("no_memories")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        memories_seen: v
            .get("memories_seen")
            .and_then(Value::as_str)
            .map(str::to_string),
        slide_seconds: v
            .get("slide_seconds")
            .and_then(Value::as_u64)
            .map(|n| n.clamp(1, 60) as u32),
        copy_png: v.get("copy_png").and_then(Value::as_bool).unwrap_or(false),
        copy_size: v
            .get("copy_size")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(3),
        copy_no_place: v
            .get("copy_no_place")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        copy_folder: v
            .get("copy_folder")
            .and_then(Value::as_str)
            .map(String::from),
        album_order: v
            .get("album_order")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(2),
        private_minutes: v
            .get("private_minutes")
            .and_then(Value::as_u64)
            .map(|n| n.min(24 * 60) as u32),
        no_stacks: v.get("no_stacks").and_then(Value::as_bool).unwrap_or(false),
        hide_screenshots: v
            .get("hide_screenshots")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        hide_documents: v
            .get("hide_documents")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        no_world: v.get("no_world").and_then(Value::as_bool).unwrap_or(false),
        no_updates: v
            .get("no_updates")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        offline: v.get("offline").and_then(Value::as_bool).unwrap_or(false),
        content: v.get("content").and_then(Value::as_bool).unwrap_or(false),
        reading: v["reading"].as_bool().unwrap_or(false),
        look_online: v["look_online"].as_bool().unwrap_or(false),
        marks_in_files: v["marks_in_files"].as_bool().unwrap_or(false),
        people: v.get("people").and_then(Value::as_bool).unwrap_or(false),
        maps: v.get("maps").and_then(Value::as_bool).unwrap_or(false),
        volume: v
            .get("volume")
            .and_then(|b| b.as_f64())
            .map(|b| b.clamp(0.0, 1.0) as f32),
        muted: v.get("muted").and_then(|b| b.as_bool()).unwrap_or(false),
        exact_places: v
            .get("exact_places")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        place_server: v
            .get("place_server")
            .and_then(Value::as_str)
            .filter(|s| s.starts_with("https://"))
            .map(str::to_string),
    }
}

/// Saves, keeping any keys a newer version wrote.
pub fn save(s: &Settings) {
    let f = file();
    let v: Value =
        serde_json::from_str(&good(std::fs::read_to_string(&f).ok(), &GOOD)).unwrap_or(json!({}));
    // (broken by hand meanwhile: that one is kept beside, and it stays offline when that may have
    // been wanted)
    let mut s = s.clone();
    s.offline |= keep_if_broken(&f).is_some_and(|(_, offline)| offline);
    let s = &s;
    // (your other computers get to know)
    if portable(&from_json(&v.to_string())) != portable(s) {
        crate::results::due();
    }
    let v = with(v, s);
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = drivedeck_core::core::atomic_write(
        &f,
        serde_json::to_string_pretty(&v)
            .unwrap_or_default()
            .as_bytes(),
    );
}

/// The settings, in what's there already.
fn with(mut v: Value, s: &Settings) -> Value {
    if let Some(r) = s.row {
        v["row"] = json!(r.round());
    }
    v["background"] = json!(s.background.id());
    v["glass_picked"] = json!(s.glass_picked);
    v["maps"] = json!(s.maps);
    v["content"] = json!(s.content);
    v["reading"] = json!(s.reading);
    v["look_online"] = json!(s.look_online);
    v["people"] = json!(s.people);
    v["marks_in_files"] = json!(s.marks_in_files);
    v["no_memories"] = json!(s.no_memories);
    v["share_results"] = json!(s.share_results);
    v["welcome"] = json!(s.welcome);
    v["slide_seconds"] = json!(s.slide_seconds);
    v["copy_png"] = json!(s.copy_png);
    v["copy_size"] = json!(s.copy_size);
    v["copy_no_place"] = json!(s.copy_no_place);
    v["copy_folder"] = json!(s.copy_folder);
    v["album_order"] = json!(s.album_order);
    v["no_stacks"] = json!(s.no_stacks);
    v["hide_screenshots"] = json!(s.hide_screenshots);
    v["hide_documents"] = json!(s.hide_documents);
    v["private_minutes"] = json!(s.private_minutes);
    v["memories_seen"] = json!(s.memories_seen);
    v["no_updates"] = json!(s.no_updates);
    v["no_world"] = json!(s.no_world);
    v["offline"] = json!(s.offline);
    if let Some((width, height, full)) = s.window {
        v["window"] = json!({"width": width, "height": height, "full": full});
    }
    v["exact_places"] = json!(s.exact_places);
    v["volume"] = json!(s.volume);
    v["muted"] = json!(s.muted);
    v["accounts_off"] = json!(s.accounts_off);
    v["folders"] = json!(s.folders);
    v["left_out"] = s
        .left_out
        .iter()
        .map(|(a, f)| json!({"in": a, "folder": f}))
        .collect();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_is_never_forgotten_because_the_file_cannot_be_read() {
        use std::io::{Error, ErrorKind};
        let ok = |t: &str| may_go_online(Ok(t.into()));
        assert!(ok("") && ok("{}") && ok(r#"{"offline": false}"#));
        assert!(!ok(r#"{"offline": true}"#) && !ok(r#"{"offline": true "maps": 1}"#));
        assert!(may_go_online(Err(Error::from(ErrorKind::NotFound))));
        assert!(!may_go_online(Err(Error::from(
            ErrorKind::PermissionDenied
        ))));
    }

    #[test]
    fn the_first_steps_are_for_who_is_new() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("settings.json");
        assert!(new_here(&f));
        std::fs::write(&f, "{}").unwrap();
        assert!(!new_here(&f) && !from_json("{}").welcome);
        assert!(from_json(r#"{"welcome": true}"#).welcome);
    }

    #[test]
    fn only_what_fits_any_computer_goes_along() {
        let mut a = Settings {
            slide_seconds: Some(9),
            no_stacks: true,
            people: true,
            offline: true,
            folders: vec!["/x".into()],
            ..Settings::default()
        };
        let goes = portable(&a);
        assert_eq!(
            goes.keys().collect::<Vec<_>>(),
            ["no_stacks", "slide_seconds"]
        );
        let mut b = Settings {
            window: Some((800.0, 600.0, false)),
            place_server: Some("https://x".into()),
            ..Settings::default()
        };
        for (k, v) in goes {
            take(&mut b, &k, Some(v));
        }
        take(&mut b, "people", Some(json!(true)));
        take(&mut b, "offline", Some(json!(true)));
        assert!(b.no_stacks && b.slide_seconds == Some(9) && !b.people && !b.offline);
        assert!(b.window.is_some() && b.place_server.is_some());
        assert_eq!(portable(&a), portable(&b));
        take(&mut a, "slide_seconds", None);
        assert_eq!(portable(&a).len(), 1);
    }

    #[test]
    fn a_mistake_made_meanwhile_loses_nothing() {
        let last = std::sync::Mutex::new(None);
        let of = |t: &str| good(Some(t.into()), &last);
        assert_eq!(of("{,"), "{,");
        let fine = r#"{"offline": true, "folders": ["/x"]}"#;
        assert_eq!(of(fine), fine);
        assert_eq!(of(r#"{"offline": true,, "folders": []}"#), fine);
        assert_eq!((of(""), good(None, &last)), ("{}".into(), "{}".into()));
        assert_eq!(of("{}"), "{}");
    }

    #[test]
    fn broken_settings_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("settings.json");
        std::fs::write(&f, r#"{"maps": true "row": 3, "offline": false}"#).unwrap();
        let (kept, offline) = keep_if_broken(&f).unwrap();
        assert!(!offline && std::fs::read_to_string(kept).unwrap().contains("maps"));
        assert!(!f.exists() && keep_if_broken(&f).is_none());
        // (it said to stay offline, or was cut off before that)
        for t in [r#"{"offline" : true "maps": 1}"#, r#"{"maps": tr"#] {
            std::fs::write(&f, t).unwrap();
            assert!(keep_if_broken(&f).unwrap().1);
            assert!(!may_go_online(std::fs::read_to_string(&f)), "{t}");
            assert!(keep_if_broken(&f).is_none());
        }
        std::fs::write(&f, r#"{"maps": true}"#).unwrap();
        assert!(keep_if_broken(&f).is_none() && f.exists());
    }

    #[test]
    fn reads_what_it_knows_and_survives_junk() {
        let b = |t| from_json(t).background;
        assert_eq!(b(r#"{"background": "glow", "later": 1}"#), Background::Glow);
        assert_eq!(b(r#"{"background": "purple"}"#), Background::Glass);
        assert_eq!(
            Background::Dark.next(false),
            Background::Glow,
            "no glass here"
        );
        assert_eq!(Background::Dark.next(true), Background::Glass);
        assert!(
            !from_json(r#"{"background": "glow"}"#).maps,
            "off until asked for"
        );
        assert!(from_json(r#"{"maps": true}"#).maps);
        assert!(!Settings::default().marks_in_files && !from_json("{}").marks_in_files);
        assert!(from_json(r#"{"marks_in_files": true}"#).marks_in_files);
        assert!(
            !from_json(r#"{"maps": true}"#).exact_places,
            "its own switch"
        );
        let s = from_json(r#"{"exact_places": true, "place_server": "http://plain"}"#);
        assert!(s.exact_places && s.place_server.is_none(), "https only");
        assert_eq!(from_json("not json"), Settings::default());
        let w = from_json(r#"{"window": {"width": 1200, "height": 700.5, "full": true}}"#).window;
        assert_eq!(w, Some((1200.0, 700.5, true)));
        assert_eq!(from_json(r#"{"window": {"width": 1200}}"#).window, None);
        let s = from_json(
            r#"{"accounts_off": ["/c/a", 3], "left_out": [{"in": "/c/b", "folder": "T/"}, {"in": "/c/b", "folder": ""}, 7]}"#,
        );
        assert_eq!(s.accounts_off, ["/c/a"]);
        assert_eq!(s.left_out, [("/c/b".to_string(), "T/".to_string())]);
        assert_eq!(
            from_json(r#"{"glass_library": "yes"}"#),
            Settings::default()
        );
    }
}
